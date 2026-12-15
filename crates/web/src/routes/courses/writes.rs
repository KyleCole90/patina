//! Course write API actions:
//! - `PUT /api/v1/courses/:id` (`courses#update`)
//! - `POST /api/v1/accounts/:account_id/courses` (`courses#create`)
//! - `DELETE /api/v1/courses/:id` (`courses#destroy`)
//! - `PUT /api/v1/accounts/:account_id/courses` (`courses#batch_update`)
//! - `POST /api/v1/courses/:course_id/reset_content` (`courses#reset_content`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, RubyValue, Value as YamlVal};
use canvas_db::courses_rows::{self as cdb, CourseAuditRecord, CourseUpdateFields, NewCourseRow};
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as mdb, NewContentMigration};
use canvas_jobs::progress;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::error_pages::ErrorAt;
use crate::routes::courses::settings::{
    bad_request_msg, english_context_full, flag_enabled, get_yaml_val, normalize_due_time,
    param_to_bool, random_uuid, yaml_to_json,
};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user,
    strip_json, unauthorized, view,
};

pub async fn api_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_update_action(call, id, lang)).await
}

pub async fn api_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_create_action(call, account_id, lang, None)).await
}

/// `POST /courses` (`courses#create` from the web): the domain root's
/// manually-created courses account, no SIS or `offer` params (API only),
/// audit source `manual`, and a redirect to the course for HTML. That
/// sub-account is made on first use, as Rails does; a later fallback reruns
/// in Rails, which finds it.
pub async fn web_create(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    let web = WebDestroy::from_req(&req, crate::routes::inbox::wants_json(&req));
    api::serve_json(app, req, move |call| async move {
        if call.ctx.login.is_none() {
            return super::web_require_user(&call, web.accept_json);
        }
        english(&call, lang.as_deref()).await?;
        // `@domain_root_account.manually_created_courses_account`, found or made
        let pool = call.ctx.app.db.default_pool();
        let mcc = super::manually_created_courses_account(pool, call.ctx.domain_root_account.id, call.ctx.clock.now_naive()).await?;
        api_create_action(call, mcc.to_string(), lang, Some(web)).await
    })
    .await
}

pub async fn api_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_destroy_action(call, id, lang, None)).await
}

/// The web form's `courses#destroy` (`DELETE /courses/:id`, or a POST with
/// `_method=delete`): the same action without the API's event check, its
/// audit source `manual`, and a flash notice with a dashboard redirect for HTML.
pub(crate) struct WebDestroy {
    pub accept_json: bool,
    pub headers: HeaderMap,
    /// `cache_buster` (an `after_action`) skips XHRs.
    pub xhr: bool,
}

impl WebDestroy {
    fn from_req(req: &Request, accept_json: bool) -> Self {
        let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"));
        WebDestroy { accept_json, headers: req.headers().clone(), xhr }
    }

    /// The action finished: `cache_buster` adds the no-cache headers.
    fn finish(&self, res: Response) -> Response {
        crate::routes::auth::login_redirect::cache_buster(self.xhr, res)
    }
}

pub async fn web_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let web = WebDestroy::from_req(&req, crate::routes::inbox::wants_json(&req) || id.ends_with(".json"));
    api::serve_json(app, req, move |call| api_destroy_action(call, id, lang, Some(web))).await
}

pub async fn api_batch_update(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_batch_update_action(call, account_id, lang)).await
}

pub async fn api_reset_content(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_reset_content_action(call, course_id, lang)).await
}

pub async fn web_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let is_post = *req.method() == Method::POST;
    let headers = req.headers().clone();
    let accept_json = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"))
        || id.ends_with(".json");
    // `cache_buster` (an `after_action`) skips XHRs
    let xhr = headers
        .get("x-requested-with")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"));
    api::serve_json(app, req, move |call| async move {
        // require_user halts before the cache_buster after_action.
        if call.ctx.login.is_none() {
            return super::web_require_user(&call, accept_json);
        }
        let res = web_update_action(call, id, is_post, headers, accept_json, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    })
    .await
}

pub async fn update_nav(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept_json = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"));
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let res = super::non_api_json(update_nav_action(call, course_id, accept_json, lang).await)?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

// ============================================================================
// `PUT /api/v1/courses/:id` (`courses#update`)
// ============================================================================

const VALID_DEFAULT_VIEWS: &[&str] = &["feed", "wiki", "modules", "syllabus", "assignments"];

async fn api_update_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, strip_json(&raw_id), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;
    let me = call.ctx.login.as_ref().unwrap().user.id;
    run_course_update(call, course, me, true, None, true).await
}

/// `Course#storage_quota=`: `to_f`, nothing for zero or less or for the
/// account's default (`Account#default_storage_quota`, inherited), then the
/// bigint column's cast, which raises past its range.
fn storage_quota_value(val: f64, account_default: i64) -> Result<Option<i64>, Fallback> {
    if val.is_nan() || val <= 0.0 || val == account_default as f64 {
        return Ok(None);
    }
    let v = val.trunc();
    if v >= 9_223_372_036_854_775_808.0 {
        return Err(Fallback::after_write("ActiveModel::RangeError storage_quota"));
    }
    Ok(Some(v as i64))
}

/// A `length: { maximum: 255 }` error, after the attribute's others.
fn push_too_long(errors: &mut Map<String, Value>, attr: &str) {
    let e = json!({ "attribute": attr, "message": "is too long (maximum is 255 characters)", "type": "too_long" });
    match errors.get_mut(attr) {
        Some(Value::Array(a)) => a.push(e),
        _ => {
            errors.insert(attr.to_string(), Value::Array(vec![e]));
        }
    }
}

/// An integer column's range check on save (`ActiveModel::RangeError`).
fn integer_column(v: i64, name: &'static str) -> Result<i32, Fallback> {
    i32::try_from(v).map_err(|_| Fallback::after_write(name))
}

/// `String#to_f`: the longest leading float (`1_000`, `1e6`, `.5`), else 0.
fn ruby_to_f(s: &str) -> f64 {
    let b = s.trim_start().as_bytes();
    let mut out = String::new();
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        out.push(b[0] as char);
        i = 1;
    }
    let digits = |i: &mut usize, out: &mut String| {
        let start = *i;
        while *i < b.len() {
            if b[*i].is_ascii_digit() {
                out.push(b[*i] as char);
                *i += 1;
            } else if b[*i] == b'_' && *i > start && *i + 1 < b.len() && b[*i + 1].is_ascii_digit() {
                *i += 1;
            } else {
                break;
            }
        }
        *i > start
    };
    let int = digits(&mut i, &mut out);
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        out.push('.');
        i += 1;
        digits(&mut i, &mut out);
    } else if !int {
        return 0.0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut exp = String::from("e");
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            exp.push(b[j] as char);
            j += 1;
        }
        let mut k = j;
        if digits(&mut k, &mut exp) {
            out.push_str(&exp);
        }
    }
    out.parse().unwrap_or(0.0)
}

/// `@course.course_paces.find_each(&:create_publish_progress)`
async fn republish_course_paces(
    tx: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    pace_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if pace_ids.is_empty() {
        return Ok(());
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let interval: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
        .await?
        .map_or(300, |s| crate::api::paginate::ruby_to_i(&s));
    let run_at = now + chrono::TimeDelta::seconds(interval);
    for &pace_id in pace_ids {
        let progress = progress::create(&mut *tx, "course_pace_publish", "CoursePace", pace_id, None, now).await?;
        crate::routes::pacing::run_publish_progress(&mut *tx, shard, &progress, pace_id, None, run_at, now).await?;
    }
    Ok(())
}

/// `abstract_course` / `grading_standard` in `course_params` assign the
/// `belongs_to` association: anything but nil raises.
fn association_params(cm: &indexmap::IndexMap<String, Param>) -> Result<(), Fallback> {
    for (key, class) in [("abstract_course", "AbstractCourse"), ("grading_standard", "GradingStandard")] {
        let Some(p) = cm.get(key).filter(|p| !matches!(p, Param::Null)) else { continue };
        let (inspect, given) = match p {
            Param::Str(s) => (format!("{s:?}"), "String"),
            Param::Num(n) if n.contains(['.', 'e', 'E']) => (n.clone(), "Float"),
            Param::Num(n) => (n.clone(), "Integer"),
            Param::Bool(b) => (b.to_string(), if *b { "TrueClass" } else { "FalseClass" }),
            Param::List(_) => ("[...]".to_string(), "Array"),
            Param::Hash(_) | Param::Null => ("{...}".to_string(), "ActionController::Parameters"),
        };
        return Err(Fallback::raised(
            "ActiveRecord::AssociationTypeMismatch",
            format!("{class}(#0) expected, got {inspect} which is an instance of {given}(#0)"),
        ));
    }
    Ok(())
}

/// `course_params`: the keys `params_for_update` permits.
const COURSE_PERMITTED: &[&str] = &[
    "name", "group_weighting_scheme", "start_at", "conclude_at", "grading_standard_id", "grade_passback_setting",
    "is_public", "is_public_to_auth_users", "allow_student_wiki_edits", "show_public_context_messages", "syllabus_body",
    "syllabus_course_summary", "public_description", "allow_student_forum_attachments", "allow_student_discussion_topics",
    "allow_student_discussion_editing", "show_total_grade_as_points", "default_wiki_editing_roles",
    "allow_student_organized_groups", "course_code", "default_view", "open_enrollment", "allow_wiki_comments",
    "turnitin_comments", "self_enrollment", "license", "indexed", "abstract_course", "storage_quota", "storage_quota_mb",
    "restrict_enrollments_to_course_dates", "use_rights_required", "restrict_student_past_view",
    "restrict_student_future_view", "restrict_quantitative_data", "grading_standard", "grading_standard_enabled",
    "course_grading_standard_enabled", "locale", "integration_id", "hide_final_grades", "hide_distribution_graphs",
    "hide_sections_on_course_users_page", "lock_all_announcements", "public_syllabus", "quiz_engine_selected",
    "public_syllabus_to_auth", "course_format", "time_zone", "organize_epub_by_content_type",
    "enable_offline_web_export", "show_announcements_on_home_page", "home_page_announcement_limit",
    "allow_final_grade_override", "filter_speed_grader_by_student_group", "homeroom_course", "template", "course_color",
    "homeroom_course_id", "sync_enrollments_from_homeroom", "friendly_name", "enable_course_paces", "default_due_time",
    "conditional_release", "post_manually", "horizon_course", "career_learning_library_only", "disable_csp",
    "default_student_gradebook_view",
];

/// Settings `update` assigns before `disable_csp!` / `inherit_csp!`.
const PRE_CSP_SETTINGS: &[&str] = &[
    "lock_all_announcements", "usage_rights_required", "course_color", "default_due_time",
    "image_url", "image_id", "banner_image_url", "banner_image_id",
];

/// Permitted keys `update` also reads from `params[:course]` itself, so a
/// content-only editor's request still applies them.
const READ_FROM_COURSE_PARAMS: &[&str] = &["group_weighting_scheme", "lock_all_announcements", "course_color"];

async fn run_course_update(
    call: Call,
    course: cdb::CourseFull,
    me: i64,
    api_req: bool,
    headers_opt: Option<HeaderMap>,
    accept_json: bool,
) -> Outcome {
    let params = &call.params;

    // `params[:offer]` sets `params[:course][:event] = :offer`
    let top_offer = params.has("offer") && param_to_bool(params.value("offer"))?;
    // `if params[:update_default_pages]`: any value but nil
    let update_default_pages = params.value("update_default_pages").is_some_and(|v| !matches!(v, Param::Null));
    // `params.key?(:override_sis_stickiness) && !value_to_boolean(...)`:
    // `params_for_update.except(*@course.stuck_sis_fields)`
    let keep_stuck = params.has("override_sis_stickiness") && !param_to_bool(params.value("override_sis_stickiness"))?;
    let stuck_fields: Vec<String> = if keep_stuck {
        course.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|f| !f.is_empty()).map(str::to_string).collect()
    } else {
        Vec::new()
    };
    let stuck = |f: &str| stuck_fields.iter().any(|s| s == f);

    let course_map = match params.value("course") {
        None => None,
        Some(Param::Hash(m)) => Some(m),
        Some(_) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'permit' for an instance of String".into(),
            ));
        }
    };

    // Event-only path (`params[:course][:event]` with no other `course[...]` keys) runs BEFORE `update_course_details`
    let (single_event, mixed_event): (Option<&str>, Option<&str>) =
        if top_offer && course_map.is_none_or(|m| m.is_empty() || (m.len() == 1 && m.contains_key("event"))) {
            (Some("offer"), None)
        } else if let Some(cm) = course_map {
            if cm.len() == 1 && cm.contains_key("event") {
                (cm.get("event").and_then(Param::text), None)
            } else if top_offer {
                (None, Some("offer"))
            } else if cm.contains_key("event") {
                (None, cm.get("event").and_then(Param::text))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

    if let Some(ev) = single_event {
        return handle_course_event_only(&call, &course, me, ev, api_req, accept_json, headers_opt.as_ref()).await;
    }

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (
        can_update_details,
        can_update,
        can_manage_visibility,
        can_manage_grades,
        can_manage_storage,
        can_manage_courses_admin,
        can_manage_sis,
    ) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a = &p.facts.accounts[&AccountId(course.account_id)];
            let r = &p.facts.accounts[&AccountId(course.root_account_id)];
            (
                p.grants(c, Some(UserId(me)), "update_course_details"),
                p.grants(c, Some(UserId(me)), "update"),
                p.grants(c, Some(UserId(me)), "manage_course_visibility"),
                p.grants(c, Some(UserId(me)), "manage_grades"),
                p.grants(a, Some(UserId(me)), "manage_storage_quotas"),
                p.grants(a, Some(UserId(me)), "manage_courses_admin"),
                p.grants(r, Some(UserId(me)), "manage_sis"),
            )
        })
        .await?;
    if !can_update_details {
        if !api_req && !accept_json {
            return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, js_env_from_view: true, ..ErrorAt::default() }));
        }
        return Ok(unauthorized(&call));
    }
    // `return render_update_success if params[:for_reload]`
    if params.value("for_reload").is_some_and(|v| !matches!(v, Param::Null)) {
        return render_course_update_success(&call, course.id, me, api_req, headers_opt.as_ref(), accept_json).await;
    }

    let Some(raw_cm) = course_map else {
        // No `course[...]` params: render success immediately (like Rails no-op update)
        return render_course_update_success(&call, course.id, me, api_req, headers_opt.as_ref(), accept_json).await;
    };
    // Content-only editors: `params_for_update.slice(:syllabus_body)`. The
    // keys Rails reads from `params[:course]` itself still apply.
    let content_only;
    let cm = if can_update {
        raw_cm
    } else {
        content_only = raw_cm
            .iter()
            .filter(|(k, _)| {
                k.as_str() == "syllabus_body" || !COURSE_PERMITTED.contains(&k.as_str()) || READ_FROM_COURSE_PARAMS.contains(&k.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<indexmap::IndexMap<String, Param>>();
        &content_only
    };

    let get_str = |k: &str| -> Option<String> {
        cm.get(k).and_then(|p| match p {
            Param::Str(s) => Some(s.clone()),
            Param::Num(s) => Some(s.clone()),
            Param::Bool(b) => Some(b.to_string()),
            Param::Null => Some(String::new()),
            _ => None,
        })
    };

    let pool_early = call.ctx.app.db.default_pool();
    // Check for truly complex/callback-heavy fields that require Rails.
    // Form submissions often send no-op values (e.g. account_id == current,
    // locale == "", blueprint == "0", disable_csp == "0"); don't fall back on no-ops.
    // `update_image(params, "image")` and `"banner_image"`: (setting, new
    // url, new id) for the settings write below
    let mut image_updates: Vec<(&'static str, Option<String>, Option<String>)> = Vec::new();
    for setting in ["image", "banner_image"] {
        let url = cm.get(&format!("{setting}_url")).filter(|p| !matches!(p, Param::Null));
        let id = cm.get(&format!("{setting}_id")).filter(|p| !matches!(p, Param::Null));
        if url.is_some() && id.is_some() {
            // `respond_to do |format| format.json { ... }; return; end`: the
            // `return` leaves update_image before respond_to renders anything
            continue;
        }
        let text = |p: &Param| match p {
            Param::Str(s) | Param::Num(s) => Some(s.clone()),
            Param::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        let mut next: Option<(Option<String>, Option<String>)> = None;
        if let Some(u) = url {
            // the setting writer's `val.to_s.presence`
            let u = text(u).ok_or_else(|| Fallback::no_method_on("to_s", u))?;
            next = Some(((!u.trim().is_empty()).then_some(u), None));
        }
        if let Some(i) = id {
            let raw = text(i).unwrap_or_default();
            let found = match crate::api::find::where_id(&raw) {
                Some(aid) => cdb::course_active_attachment_exists(pool_early, course.id, aid).await?,
                None => false,
            };
            if !found {
                // the same early `return` as above: the setting is left alone
                continue;
            }
            next = Some((None, (!raw.trim().is_empty()).then_some(raw)));
        }
        if cm.get(&format!("remove_{setting}")).is_some_and(|p| !matches!(p, Param::Null)) {
            next = Some((None, None));
        }
        if let Some((u, i)) = next {
            image_updates.push((setting, u, i));
        }
    }
    // `disable_csp!` / `inherit_csp!`: the value their `save!` writes
    let mut csp_save: Option<bool> = None;
    let mut csp_late_color = false;
    if let Some(v) = cm.get("disable_csp").filter(|p| !matches!(p, Param::Null))
        && can_manage_courses_admin
        && !crate::routes::accounts::csp::account_csp_locked(pool_early, course.account_id).await?
    {
        if param_to_bool(Some(v))? {
            csp_save = Some(true);
        } else if get_yaml_val(&super::settings::decode_settings_yaml(course.settings.as_deref())?, "csp_disabled")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            csp_save = Some(false);
        }
    }
    // `process_incoming_html_content` + `sanitize_field :syllabus_body`, before any write
    let mut new_syllabus: Option<String> = None;
    let mut syllabus_audit_value: Option<String> = None;
    let mut syllabus_versioning = false;
    let mut version_leading = vec!["group_weighting_scheme"];
    if cm.contains_key("syllabus_body") {
        let sb = get_str("syllabus_body").unwrap_or_default();
        if !sb.is_empty() && course.syllabus_body.as_deref() != Some(sb.as_str()) {
            let ucreq = crate::user_content::Req::from(&call);
            let processed = crate::user_content::process_incoming(&ucreq, &sb).await?;
            let html = crate::user_content::sanitize(&processed)?;
            // `changes` is read before `sanitize_field` runs in before_save
            syllabus_audit_value = Some(processed);
            new_syllabus = Some(html);
        }
    }
    let mut destination = course.account_id;
    let mut destination_root = course.root_account_id;
    // `account_id` applies only for a `manage_courses_admin` user on both
    // accounts, unless sticky; otherwise Rails drops it
    if let Some(aid_s) = get_str("account_id").filter(|s| !s.is_empty())
        && !(keep_stuck && stuck("account_id"))
        && can_manage_courses_admin
    {
        let target = crate::api::find::account_id(&call.ctx, &aid_s).await?.ok_or(Fallback::NOT_FOUND)?;
        if target != course.account_id && cdb::account_chain(call.ctx.app.db.default_pool(), target).await?.is_empty() {
            return Err(Fallback::NOT_FOUND);
        }
        if target != course.account_id {
            let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(target)], ..Default::default() };
            let can_move = Perm::load(&call, &scope)
                .await?
                .ask(|p| p.grants(&p.facts.accounts[&AccountId(target)], Some(UserId(me)), "manage_courses_admin"))
                .await?;
            if can_move {
                destination = target;
                if cdb::account_chain(pool_early, target).await?.first().is_some_and(|a| a.parent_account_id.is_none()) {
                    destination_root = target;
                }
            }
        }
    }
    // `root_account_id` applies only for a site admin `manage_courses_admin` user
    if let Some(raid_s) = get_str("root_account_id").filter(|s| !s.is_empty())
        && raid_s.parse::<i64>().ok() != Some(course.root_account_id)
    {
        let site_admin = AccountId(crate::site_admin::id(&call.ctx).await?);
        let scope = GroupScope { users: vec![UserId(me)], accounts: vec![site_admin], ..Default::default() };
        let is_admin = Perm::load(&call, &scope)
            .await?
            .ask(|p| p.grants(&p.facts.accounts[&site_admin], Some(UserId(me)), "manage_courses_admin"))
            .await?;
        if is_admin {
            let id = crate::api::find::where_id(&raid_s).ok_or(Fallback::NOT_FOUND)?;
            if !cdb::account_chain(pool_early, id).await?.first().is_some_and(|a| a.parent_account_id.is_none()) {
                return Err(Fallback::NOT_FOUND);
            }
            destination_root = id;
            if cdb::account_chain(pool_early, destination).await?.last().map(|a| a.id) != Some(id) {
                destination = id;
            }
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let (blueprint, blueprint_errors) = match plan_blueprint(pool, &mut perm, &course, me, cm).await? {
        BlueprintPlanResult::Unauthorized => return Ok(unauthorized(&call)),
        BlueprintPlanResult::Ok { plan, errors } => (plan, errors),
    };
    let moving = destination != course.account_id;
    let chain = cdb::account_chain(pool, destination).await?;
    let target_chain: Vec<_> = chain.iter().map(|a| a.id).collect();
    let mut role_changes = Vec::new();
    let mut missing_roles = Vec::new();
    if moving {
        for (id, name, replacement) in cdb::course_move_roles(pool, course.id, &target_chain).await? {
            match replacement {
                None => missing_roles.push(name),
                Some(new) if new != id => role_changes.push((id, new)),
                _ => {}
            }
        }
    }
    let root_settings = Settings::parse(chain.last().and_then(|a| a.settings.as_deref()));

    // Check root account restrictions
    let prevent_rename = !can_manage_courses_admin
        && root_settings.truthy("prevent_course_renaming_by_teachers");

    // Parse existing YAML settings
    let mut yaml_entries = super::settings::decode_settings_yaml(course.settings.as_deref())?;
    let old_entries = yaml_entries.clone();

    let mut set_yaml = |key: &str, val| set_course_setting(&mut yaml_entries, key, val);

    // the boolean setting's setter writes over a different stored value;
    // `changes[:conditional_release]&.last == false` then runs
    // `disable_conditional_release` (inline outside production)
    let cr_change: Option<bool> = if cm.contains_key("conditional_release") {
        let want = param_to_bool(cm.get("conditional_release"))?;
        let stored = get_yaml_val(&old_entries, "conditional_release").and_then(|v| v.as_bool());
        (stored != Some(want)).then_some(want)
    } else {
        None
    };
    let disable_cr = cr_change == Some(false);
    let mut audit_changes: Map<String, Value> = Map::new();
    let mut fields = CourseUpdateFields {
        name: course.name.clone(),
        course_code: course.course_code.clone(),
        account_id: course.account_id,
        root_account_id: course.root_account_id,
        enrollment_term_id: course.enrollment_term_id,
        workflow_state: course.workflow_state.clone(),
        grading_standard_id: course.grading_standard_id,
        grade_passback_setting: course.grade_passback_setting.clone(),
        allow_student_forum_attachments: course.allow_student_forum_attachments,
        allow_student_organized_groups: course.allow_student_organized_groups,
        allow_student_wiki_edits: course.allow_student_wiki_edits,
        allow_wiki_comments: course.allow_wiki_comments,
        show_announcements_on_home_page: course.show_announcements_on_home_page,
        home_page_announcement_limit: course.home_page_announcement_limit,
        homeroom_course: course.homeroom_course,
        sync_enrollments_from_homeroom: course.sync_enrollments_from_homeroom,
        homeroom_course_id: course.homeroom_course_id,
        horizon_course: course.horizon_course,
        career_learning_library_only: course.career_learning_library_only,
        template: course.template,
        is_public: course.is_public,
        open_enrollment: course.open_enrollment,
        self_enrollment: course.self_enrollment,
        self_enrollment_code: course.self_enrollment_code.clone(),
        restrict_enrollments_to_course_dates: course.restrict_enrollments_to_course_dates,
        start_at: course.start_at,
        conclude_at: course.conclude_at,
        default_view: course.default_view.clone(),
        syllabus_body: course.syllabus_body.clone(),
        public_description: course.public_description.clone(),
        turnitin_comments: course.turnitin_comments.clone(),
        license: course.license.clone(),
        locale: course.locale.clone(),
        time_zone: course.time_zone.clone(),
        storage_quota: course.storage_quota,
        group_weighting_scheme: course.group_weighting_scheme.clone(),
        sis_source_id: course.sis_source_id.clone(),
        integration_id: course.integration_id.clone(),
        indexed: course.indexed,
        default_wiki_editing_roles: course.default_wiki_editing_roles.clone(),
        show_public_context_messages: course.show_public_context_messages,
        settings_yaml: String::new(),
        updated_at: call.ctx.clock.now_naive(),
    };
    // `save` writes nothing (not even `updated_at`) when no attribute changed
    let mut unchanged_fields = fields.clone();
    unchanged_fields.settings_yaml = course.settings.clone().unwrap_or_default();
    if moving {
        fields.account_id = destination;
        audit_changes.insert("account_id".into(), json!([course.account_id, destination]));
    }
    if destination_root != course.root_account_id {
        fields.root_account_id = destination_root;
        audit_changes.insert("root_account_id".into(), json!([course.root_account_id, destination_root]));
        fields.enrollment_term_id = cdb::default_enrollment_term_id(pool, destination_root).await?.ok_or(Fallback::NOT_FOUND)?;
    }


    let mut syllabus_changed = false;
    if cm.contains_key("syllabus_body") && (new_syllabus.is_some() || get_str("syllabus_body").is_some_and(|s| s.is_empty())) {
        let next = match (cm.get("syllabus_body"), &new_syllabus) {
            (_, Some(html)) => Some(html.clone()),
            (Some(Param::Null), _) => None,
            _ => Some(String::new()),
        };
        if fields.syllabus_body != next {
            let audited = syllabus_audit_value.clone().or(next.clone());
            audit_changes.insert("syllabus_body".into(), json!([fields.syllabus_body, audited]));
            fields.syllabus_body = next;
            syllabus_changed = true;
            // `update_syllabus_timestamp` (before_save, so not audited): `Time#to_s`
            let stamp = call.ctx.clock.now_naive().format("%Y-%m-%d %H:%M:%S UTC").to_string();
            set_yaml("syllabus_updated_at", Some(YamlVal::Str(stamp)));
            // `handle_syllabus_master_template_tracking` (before_save): unlink syllabus_master_template_id
            set_yaml("syllabus_master_template_id", None);
        }
    }
    if syllabus_changed {
        syllabus_versioning = crate::routes::courses::settings::flag_enabled(
            &call,
            ContextRef::Account(course.account_id),
            "syllabus_versioning",
        )
        .await?;
        // Rails reads explicitly assigned attributes before the save
        // callbacks. A published course checks its end date first.
        version_leading.extend(cm.keys().map(String::as_str).filter(|k| {
            matches!(*k, "name" | "syllabus_body" | "course_code" | "start_at" | "conclude_at")
        }));
        let callbacks = match course.workflow_state.as_str() {
            "available" | "completed" => UPDATE_VERSION_LEADING,
            _ if course.start_at.is_some() => &["name", "start_at", "conclude_at"],
            _ => CLAIMED_VERSION_LEADING,
        };
        for key in callbacks {
            if !version_leading.contains(key) {
                version_leading.push(key);
            }
        }
    }
    if cm.contains_key("friendly_name") {
        let next = match cm.get("friendly_name") {
            Some(Param::Null) => None,
            _ => get_str("friendly_name"),
        };
        let old_v = yaml_to_json(get_yaml_val(&old_entries, "alt_name"));
        let new_v = match &next {
            Some(s) => Value::String(s.clone()),
            None => Value::Null,
        };
        set_yaml("alt_name", next.map(YamlVal::Str));
        if old_v != new_v {
            audit_changes.insert("alt_name".into(), json!([old_v, new_v]));
        }
    }

    // `validates :name, :course_code, length: { maximum: 255 }` run after
    // the `validate` methods, so their errors come last
    let mut too_long: Vec<&'static str> = Vec::new();
    if !prevent_rename {
        if let Some(name) = get_str("name").filter(|_| !stuck("name")) {
            if name.chars().count() > 255 {
                too_long.push("name");
            }
            if fields.name.as_deref() != Some(name.as_str()) {
                audit_changes.insert("name".into(), json!([fields.name, name]));
                fields.name = Some(name);
            }
        }
        if let Some(code) = get_str("course_code").filter(|_| !stuck("course_code")) {
            if code.chars().count() > 255 {
                too_long.push("course_code");
            }
            if fields.course_code.as_deref() != Some(code.as_str()) {
                audit_changes.insert("course_code".into(), json!([fields.course_code, code]));
                fields.course_code = Some(code);
            }
        }
    }

    let mut errors: Map<String, Value> = Map::new();
    let add_err = |errors: &mut Map<String, Value>, attr: &str, msg: &str| {
        let entry = json!({ "attribute": attr, "message": msg, "type": msg });
        match errors.get_mut(attr) {
            Some(Value::Array(arr)) => arr.push(entry),
            _ => {
                errors.insert(attr.to_string(), Value::Array(vec![entry]));
            }
        }
    };
    if !missing_roles.is_empty() {
        let name = chain.first().and_then(|a| a.name.as_deref()).unwrap_or_default();
        add_err(&mut errors, "account_id", &format!("course roles unavailable in {name}: {}", missing_roles.join(", ")));
    }
    if destination_root != course.root_account_id && destination_root == crate::site_admin::id(&call.ctx).await? {
        add_err(&mut errors, "root_account_id", "Courses cannot be created on the site_admin account.");
    }

    for (attr, msg) in &blueprint_errors {
        add_err(&mut errors, attr, msg);
    }

    if let Some(dv) = get_str("default_view") {
        let next = if dv.is_empty() { None } else { Some(dv.clone()) };
        if fields.default_view != next {
            if !VALID_DEFAULT_VIEWS.contains(&dv.as_str()) {
                add_err(&mut errors, "default_view", "Home page is not valid");
            } else if dv == "wiki" {
                let has_fp = cdb::course_wiki_front_page_title(pool, course.id)
                    .await?
                    .is_some();
                if !has_fp {
                    add_err(&mut errors, "default_view", "A Front Page is required");
                }
            }
            audit_changes.insert("default_view".into(), json!([fields.default_view, next]));
            fields.default_view = next;
        }
    }

    if let Some(lic) = get_str("license") {
        let next = if lic.is_empty() { None } else { Some(lic) };
        // `changes` is taken before `before_save :validate_license` turns an
        // unknown license into "private"
        let saved = next.clone().map(|l| if cdb::VALID_LICENSES.contains(&l.as_str()) { l } else { "private".to_string() });
        if fields.license != next {
            audit_changes.insert("license".into(), json!([fields.license, next]));
            fields.license = saved;
        }
    }
    // after `license` in `course_permitted_params`, the order `changes` keeps
    if cm.contains_key("locale") {
        // blank sets nil; `validates_locale` checks a changed one below
        let next = get_str("locale").filter(|s| !s.is_empty());
        if fields.locale != next {
            audit_changes.insert("locale".into(), json!([fields.locale, next]));
            fields.locale = next;
        }
    }

    if cm.contains_key("grade_passback_setting") {
        if !can_manage_grades {
            if !api_req && !accept_json {
                return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, js_env_from_view: true, ..ErrorAt::default() }));
            }
            return Ok(unauthorized(&call));
        }
        let gps = get_str("grade_passback_setting").unwrap_or_default();
        if !gps.is_empty() && gps != "nightly_sync" && gps != "disabled" {
            add_err(&mut errors, "grade_passback_setting", "Invalid grade_passback_setting");
        }
        let next = if gps.is_empty() { None } else { Some(gps) };
        if fields.grade_passback_setting != next {
            audit_changes.insert(
                "grade_passback_setting".into(),
                json!([fields.grade_passback_setting, next]),
            );
            fields.grade_passback_setting = next;
        }
    }

    // `template`
    if cm.contains_key("template") {
        let b = param_to_bool(cm.get("template"))?;
        let right = if b { "add_course_template" } else { "delete_course_template" };
        let can_tpl = perm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
            .await?;
        if can_tpl && fields.template != b {
            if b && cdb::course_has_active_enrollments(pool, course.id).await? {
                add_err(&mut errors, "template", "Courses with enrollments can't become templates");
            } else if !b && cdb::course_is_templated_in_any_account(pool, course.id).await? {
                add_err(
                    &mut errors,
                    "template",
                    "Courses that are set as a template in any account can't stop being templates",
                );
            }
            audit_changes.insert("template".into(), json!([fields.template, b]));
            fields.template = b;
        }
    }

    // `apply_assignment_group_weights` & `group_weighting_scheme`
    if cm.contains_key("apply_assignment_group_weights") {
        let b = param_to_bool(cm.get("apply_assignment_group_weights"))?;
        fields.group_weighting_scheme = Some(if b { "percent" } else { "equal" }.into());
    }
    if cm.contains_key("group_weighting_scheme") {
        fields.group_weighting_scheme =
            get_str("group_weighting_scheme").filter(|s| !s.is_empty());
    }
    if fields.group_weighting_scheme != course.group_weighting_scheme {
        // `can_change_group_weighting_scheme?`
        if canvas_db::assignments_store::course_has_grading_periods(pool, course.id, Some(course.enrollment_term_id)).await? {
            let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            if !canvas_db::assignments_store::user_has_account_membership(pool, me, &chain_ids).await?
                && canvas_db::gradebook_rows::any_assignment_in_closed_grading_period(pool, course.id, call.ctx.clock.now_naive()).await?
            {
                return Ok(unauthorized(&call));
            }
        }
        if fields.group_weighting_scheme.as_deref() == Some("percent") {
            set_yaml("show_total_grade_as_points", Some(YamlVal::Bool(false)));
        }
        audit_changes.insert(
            "group_weighting_scheme".into(),
            json!([course.group_weighting_scheme, fields.group_weighting_scheme]),
        );
    }

    // `term_id` / `enrollment_term_id`
    let term_param_sent = cm.contains_key("term_id") || cm.contains_key("enrollment_term_id");
    let raw_term = get_str("enrollment_term_id")
        .filter(|s| !s.is_empty())
        .or_else(|| get_str("term_id").filter(|s| !s.is_empty()));
    let mut term_changed = false;
    if let Some(ts) = raw_term {
        if can_manage_courses_admin {
            // `api_find(@course.root_account.enrollment_terms, enrollment_term_id)`
            let Some(term_id) = crate::api::find::enrollment_term_id(&call.ctx, destination_root, &ts, true).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            if !cdb::enrollment_term_exists_in_root(pool, destination_root, term_id).await? {
                return Ok(call.error(ApiError::NotFound));
            }
            if term_id != fields.enrollment_term_id {
                audit_changes.insert(
                    "enrollment_term_id".into(),
                    json!([fields.enrollment_term_id, term_id]),
                );
                fields.enrollment_term_id = term_id;
                term_changed = true;
            }
        }
    }

    // `grading_standard_id` (and `restrict_grading_scheme_editing_to_admins`)
    let restrict_gs = !can_manage_courses_admin
        && root_settings.truthy("restrict_grading_scheme_editing_to_admins");
    if !restrict_gs && cm.contains_key("grading_standard_id") {
        let raw_gs = get_str("grading_standard_id").unwrap_or_default();
        if raw_gs.is_empty() {
            if fields.grading_standard_id.is_some() {
                audit_changes.insert(
                    "grading_standard_id".into(),
                    json!([fields.grading_standard_id, Value::Null]),
                );
                fields.grading_standard_id = None;
            }
        } else if let Ok(gs_id) = raw_gs.parse::<i64>() {
            let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            if cdb::grading_standard_for_course_exists(pool, gs_id, course.id, &chain_ids).await?
                && fields.grading_standard_id != Some(gs_id)
            {
                audit_changes.insert(
                    "grading_standard_id".into(),
                    json!([fields.grading_standard_id, gs_id]),
                );
                fields.grading_standard_id = Some(gs_id);
            }
        }
    }

    // the scheme `disable_csp!`'s early `save!` would write
    let grading_standard_pre_csp = fields.grading_standard_id;
    // `course_grading_standard_enabled=` comes later, with `attributes=`:
    // unchecked clears the scheme, checked keeps it or uses the default (0)
    if cm.contains_key("course_grading_standard_enabled") {
        let next = if param_to_bool(cm.get("course_grading_standard_enabled"))? {
            fields.grading_standard_id.or(Some(0))
        } else {
            None
        };
        if next != fields.grading_standard_id {
            fields.grading_standard_id = next;
            if next == course.grading_standard_id {
                audit_changes.remove("grading_standard_id");
            } else {
                audit_changes.insert("grading_standard_id".into(), json!([course.grading_standard_id, next]));
            }
        }
    }
    // `default_wiki_editing_roles`; `update_default_pages` rewrites the pages'
    // roles through their save callbacks
    if cm.contains_key("default_wiki_editing_roles") {
        let next = match cm.get("default_wiki_editing_roles") {
            Some(Param::Null) => Some(None),
            Some(Param::List(_) | Param::Hash(_)) => None,
            _ => get_str("default_wiki_editing_roles").map(Some),
        };
        if let Some(next) = next
            && next != fields.default_wiki_editing_roles
        {
            audit_changes.insert(
                "default_wiki_editing_roles".into(),
                json!([fields.default_wiki_editing_roles, next]),
            );
            fields.default_wiki_editing_roles = next;
        }
    }
    // `@course.wiki.update_default_wiki_page_roles(new, was || "teachers")`
    // re-saves each page still on the old roles (after the course save)
    let wiki_roles_was = course.default_wiki_editing_roles.clone().unwrap_or_else(|| "teachers".into());
    let mut wiki_callbacks = Vec::new();
    let mut wiki_role_pages: Vec<i64> = Vec::new();
    if update_default_pages
        && fields.default_wiki_editing_roles.as_deref() != Some(wiki_roles_was.as_str())
        && let Some(wid) = course.wiki_id
    {
        let pages = cdb::wiki_pages_with_roles(pool_early, wid, &wiki_roles_was).await?;
        if !pages.is_empty() {
            let wiki = canvas_db::pages_store::find_wiki(pool_early, wid).await?;
            let front_url = wiki.as_ref().and_then(|w| w.get_front_page_url()).map(str::to_string);
            let site_admin = crate::site_admin::id(&call.ctx).await?;
            let permanent_links = flag_enabled(&call, ContextRef::Account(site_admin), "permanent_page_links").await?;
            for p in pages {
                let deleted = p.workflow_state == "deleted";
                // `validate_front_page_visibility` fails the save of an
                // unpublished front page
                if p.workflow_state != "active" && !deleted && front_url.is_some() && p.url == front_url {
                    continue;
                }
                let blueprint = p.migration_id.as_deref().is_some_and(|m| m.starts_with("mastercourse_"));
                let rename = !deleted && !permanent_links && p.title_taken;
                if blueprint || rename || p.revised_at_nil {
                    wiki_callbacks.push((wid, p.id, rename, p.revised_at_nil, blueprint));
                }
                wiki_role_pages.push(p.id);
            }
        }
    }

    // `sis_course_id` (API only) / `sis_source_id`
    // (the API overwrites `sis_source_id` with `sis_course_id`)
    let sis_key = if api_req { "sis_course_id" } else { "sis_source_id" };
    if cm.contains_key(sis_key) {
        if can_manage_sis {
            let next = get_str(sis_key).filter(|s| !s.is_empty());
            if next != fields.sis_source_id {
                if let Some(ref s) = next {
                    if cdb::sis_course_id_taken(pool, course.root_account_id, s, course.id).await? {
                        let msg = format!("SIS ID \"{s}\" is already in use");
                        errors.insert(
                            "sis_source_id".into(),
                            json!([{ "attribute": "sis_source_id", "message": msg, "type": msg }]),
                        );
                    }
                }
                audit_changes.insert("sis_source_id".into(), json!([fields.sis_source_id, next]));
                fields.sis_source_id = next;
            }
        }
    }

    // `lock_all_announcements`
    let mut lock_announcements_now = false;
    if cm.contains_key("lock_all_announcements") {
        let b = param_to_bool(cm.get("lock_all_announcements"))?;
        let old = get_yaml_val(&old_entries, "lock_all_announcements")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if b {
            set_yaml("lock_all_announcements", Some(YamlVal::Bool(true)));
            lock_announcements_now = true;
            if !old {
                audit_changes.insert("lock_all_announcements".into(), json!([old, true]));
            }
        } else if old {
            set_yaml("lock_all_announcements", Some(YamlVal::Bool(false)));
            audit_changes.insert("lock_all_announcements".into(), json!([true, false]));
        } else if can_update && get_yaml_val(&old_entries, "lock_all_announcements").is_none() {
            // `attributes = params_for_update` writes the `false`
            set_yaml("lock_all_announcements", Some(YamlVal::Bool(false)));
        }
    }
    if let Some(cr) = cr_change {
        set_yaml("conditional_release", Some(YamlVal::Bool(cr)));
    }

    // `course_color`
    if let Some(color) = get_str("course_color") {
        if color.trim().is_empty() || color.len() == 1 {
            set_yaml("course_color", None);
        } else if let Some(norm) = normalize_hex_color(&color) {
            set_yaml("course_color", Some(YamlVal::Str(norm)));
        } else if csp_save.is_some() {
            // an invalid color stays in `params_for_update`, and the
            // `disable_csp!` `save!` cleared its error
            set_yaml("course_color", Some(YamlVal::Str(color.clone())));
            csp_late_color = true;
        } else {
            add_err(&mut errors, "course_color", "Invalid hexcode provided");
        }
    }

    // `default_due_time`
    if let Some(raw_dt) = get_str("default_due_time").filter(|s| !s.is_empty()) {
        let norm = normalize_due_time(&call, &raw_dt).await?;
        set_yaml("default_due_time", norm.map(YamlVal::Str));
    }

    for (setting, url, id) in &image_updates {
        for (k, v) in [(format!("{setting}_url"), url), (format!("{setting}_id"), id)] {
            let old_v = yaml_to_json(get_yaml_val(&old_entries, &k));
            let new_v = v.clone().map_or(Value::Null, Value::String);
            if old_v != new_v {
                audit_changes.insert(k.clone(), json!([old_v, new_v]));
            }
            set_yaml(&k, v.clone().map(YamlVal::Str));
        }
    }
    if let Some(disabled) = csp_save {
        set_yaml("csp_disabled", Some(YamlVal::Bool(disabled)));
    }

    // `time_zone`
    if cm.contains_key("time_zone") {
        let mut next = get_str("time_zone").filter(|s| !s.is_empty());
        if let Some(ref z) = next {
            // `time_zone=`: `ActiveSupport::TimeZone[value].name` keeps a Rails
            // name as given; one Rails doesn't know saves nil
            if z != "UTC" && !z.contains('/') && canvas_serializers::course::rails_zone_iana(z).is_none() {
                next = None;
            }
        }
        if fields.time_zone != next {
            audit_changes.insert("time_zone".into(), json!([fields.time_zone, next]));
            fields.time_zone = next;
        }
    }

    // `start_at`, `end_at`/`conclude_at`, `restrict_enrollments_to_course_dates`
    let effective_restrict = if cm.contains_key("restrict_enrollments_to_course_dates") {
        match parse_strict_bool(cm.get("restrict_enrollments_to_course_dates")) {
            Some(b) => {
                // the attribute casts "" (the form's hidden field when unset) to nil
                let blank = match cm.get("restrict_enrollments_to_course_dates") {
                    Some(Param::Null) | None => true,
                    Some(Param::Str(s)) => s.is_empty(),
                    _ => false,
                };
                let stored = (!blank).then_some(b);
                if fields.restrict_enrollments_to_course_dates != stored && !stuck("restrict_enrollments_to_course_dates") {
                    audit_changes.insert(
                        "restrict_enrollments_to_course_dates".into(),
                        json!([fields.restrict_enrollments_to_course_dates, stored]),
                    );
                    fields.restrict_enrollments_to_course_dates = stored;
                }
                b
            }
            None => {
                add_err(
                    &mut errors,
                    "restrict_enrollments_to_course_dates",
                    "The argument provided is expected to be of type boolean.",
                );
                false
            }
        }
    } else {
        fields.restrict_enrollments_to_course_dates.unwrap_or(false)
    };
    if cm.contains_key("start_at") && !stuck("start_at") {
        fields.start_at = parse_course_timestamp(&call, cm.get("start_at")).await?;
    }
    if stuck("conclude_at") {
    } else if api_req && cm.contains_key("end_at") {
        fields.conclude_at = parse_course_timestamp(&call, cm.get("end_at")).await?;
    } else if cm.contains_key("conclude_at") {
        fields.conclude_at = parse_course_timestamp(&call, cm.get("conclude_at")).await?;
    }
    if !effective_restrict {
        if matches!(fields.workflow_state.as_str(), "created" | "claimed") && !stuck("start_at") {
            fields.start_at = None;
        }
        if !stuck("conclude_at") {
            fields.conclude_at = None;
        }
    }
    if let (Some(s), Some(e)) = (fields.start_at, fields.conclude_at) {
        if e < s {
            add_err(&mut errors, "conclude_at", "End date cannot be before start date");
        }
    }
    let start_changed = fields.start_at != course.start_at;
    let end_changed = fields.conclude_at != course.conclude_at;
    let restrict_changed =
        fields.restrict_enrollments_to_course_dates != course.restrict_enrollments_to_course_dates;
    let mut avail_needs_perm = Vec::new();
    if start_changed && (effective_restrict || fields.start_at.is_some()) {
        avail_needs_perm.push("start_at");
    }
    if end_changed && (effective_restrict || fields.conclude_at.is_some()) {
        avail_needs_perm.push("conclude_at");
    }
    if restrict_changed {
        avail_needs_perm.push("restrict_enrollments_to_course_dates");
    }
    if !avail_needs_perm.is_empty() {
        let can_avail = perm
            .ask(|p| {
                p.grants(
                    &p.facts.courses[&CourseId(course.id)],
                    Some(UserId(me)),
                    "edit_course_availability",
                )
            })
            .await?;
        if !can_avail {
            if !api_req && !accept_json {
                return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, js_env_from_view: true, ..ErrorAt::default() }));
            }
            return Ok(unauthorized(&call));
        }
    }
    // the audit data is `changes.to_json`: the times in `Time.zone`
    let audit_zone = crate::time_parse::request_zone(&call.ctx).await?;
    let fmt_dt = |d: Option<chrono::NaiveDateTime>| d.map(|t| crate::time_parse::oj_time(&audit_zone, t));
    if start_changed {
        audit_changes.insert("start_at".into(), json!([fmt_dt(course.start_at), fmt_dt(fields.start_at)]));
    }
    if end_changed {
        audit_changes.insert("conclude_at".into(), json!([fmt_dt(course.conclude_at), fmt_dt(fields.conclude_at)]));
    }
    let availability_changed = start_changed || end_changed || restrict_changed;
    let mut invalidate_enrollment_states = false;
    // `@course.course_paces.find_each(&:create_publish_progress)`, before the save
    let republish_paces = if availability_changed || (term_changed && term_param_sent) {
        cdb::course_pace_ids(pool, course.id).await?
    } else {
        Vec::new()
    };
    if (moving || restrict_changed || term_changed || (effective_restrict && (start_changed || end_changed)))
        && cdb::course_has_any_enrollments(pool, course.id).await?
    {
        invalidate_enrollment_states = true;
    }

    let old_is_public = fields.is_public;
    let old_is_public_to_auth = get_yaml_val(&old_entries, "is_public_to_auth_users")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut new_is_public_to_auth = old_is_public_to_auth;

    if cm.contains_key("is_public") {
        let b = param_to_bool(cm.get("is_public"))?;
        if fields.is_public != Some(b) {
            audit_changes.insert("is_public".into(), json!([fields.is_public, b]));
            fields.is_public = Some(b);
        }
    }
    if cm.contains_key("is_public_to_auth_users") {
        let b = param_to_bool(cm.get("is_public_to_auth_users"))?;
        set_yaml("is_public_to_auth_users", Some(YamlVal::Bool(b)));
        new_is_public_to_auth = b;
        if b != old_is_public_to_auth {
            audit_changes.insert("is_public_to_auth_users".into(), json!([old_is_public_to_auth, b]));
        }
    }
    // `visibility_configuration(params[:course])`; its custom options run
    // after `@course.attributes = params_for_update` (below)
    let mut custom_visibility: Vec<(&'static str, String)> = Vec::new();
    if let Some(cv) = get_str("course_visibility").filter(|s| !s.trim().is_empty()) {
        if can_manage_visibility {
            // `apply_overridden_course_visibility`: the root offers no
            // override options, so any other value is "course"
            set_yaml("overridden_course_visibility", None);
            match cv.as_str() {
                "institution" => {
                    set_yaml("is_public_to_auth_users", Some(YamlVal::Bool(true)));
                    new_is_public_to_auth = true;
                    fields.is_public = Some(false);
                }
                "public" => {
                    fields.is_public = Some(true);
                }
                _ => {
                    set_yaml("is_public_to_auth_users", Some(YamlVal::Bool(false)));
                    new_is_public_to_auth = false;
                    fields.is_public = Some(false);
                }
            }
            if fields.is_public != old_is_public {
                audit_changes.insert("is_public".into(), json!([old_is_public, fields.is_public]));
            }
            if new_is_public_to_auth != old_is_public_to_auth {
                audit_changes.insert(
                    "is_public_to_auth_users".into(),
                    json!([old_is_public_to_auth, new_is_public_to_auth]),
                );
            }
            // `params[:custom_course_visibility].present? && !value_to_boolean(...)`
            let custom_given = match cm.get("custom_course_visibility") {
                None | Some(Param::Null) | Some(Param::Bool(false)) => false,
                Some(Param::Str(s)) => !s.trim().is_empty(),
                Some(Param::List(l)) => !l.is_empty(),
                Some(Param::Hash(h)) => !h.is_empty(),
                Some(_) => true,
            };
            if custom_given && !param_to_bool(cm.get("custom_course_visibility"))? {
                custom_visibility = vec![("syllabus", "inherit".into()), ("files", "inherit".into())];
            } else {
                for key in ["syllabus", "files"] {
                    if let Some(v) = get_str(&format!("{key}_visibility_option")).filter(|v| !v.trim().is_empty()) {
                        custom_visibility.push((key, v));
                    }
                }
            }
        }
    }

    // `self_enrollment` & `set_self_enrollment_code`
    if cm.contains_key("self_enrollment") {
        let b = param_to_bool(cm.get("self_enrollment"))?;
        if fields.self_enrollment != Some(b) {
            audit_changes.insert("self_enrollment".into(), json!([fields.self_enrollment, b]));
            fields.self_enrollment = Some(b);
        }
    }
    if fields.self_enrollment == Some(true)
        && fields.self_enrollment_code.is_none()
        && super::self_enroll::allowed(chain.iter().map(|a| a.settings.as_deref()), fields.sis_source_id.is_some())
    {
        fields.self_enrollment_code = super::self_enroll::generate_code(pool).await?;
    }

    // `career_learning_library_only` (`set_career_learning_library_only`)
    if cm.contains_key("career_learning_library_only") {
        let want = param_to_bool(cm.get("career_learning_library_only"))?;
        let acct_settings = Settings::parse(chain.first().and_then(|a| a.settings.as_deref()));
        let horizon_acct_val = match acct_settings.get("horizon_account") {
            Some(yaml_rust2::Yaml::Boolean(true)) => true,
            Some(yaml_rust2::Yaml::Hash(h)) => h.iter().any(|(k, v)| {
                matches!(k, yaml_rust2::Yaml::String(s) if s == "value" || s == ":value")
                    && matches!(v, yaml_rust2::Yaml::Boolean(true))
            }),
            _ => false,
        };
        let is_horizon_acct = horizon_acct_val
            && flag_enabled(&call, ContextRef::Account(course.account_id), "horizon_course_setting")
                .await?;
        let ms2 = is_horizon_acct
            && flag_enabled(
                &call,
                ContextRef::Account(course.root_account_id),
                "horizon_learning_library_ms2",
            )
            .await?;
        let eff = want && ms2;
        if fields.career_learning_library_only != eff {
            audit_changes.insert(
                "career_learning_library_only".into(),
                json!([fields.career_learning_library_only, eff]),
            );
            fields.career_learning_library_only = eff;
        }
    }

    // `horizon_course`
    let mut horizon_activated = false;
    // the checks read `params[:course]`; the attributes `params_for_update`
    let raw_text = |k: &str| raw_cm.get(k).and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        Param::Bool(b) => Some(b.to_string()),
        _ => None,
    });
    if raw_cm.contains_key("horizon_course") {
        let raw_hc = raw_text("horizon_course").unwrap_or_default();
        if !cm.contains_key("horizon_course") {
            if !raw_hc.is_empty()
                && !flag_enabled(&call, ContextRef::Account(course.account_id), "horizon_course_setting").await?
            {
                add_err(&mut errors, "horizon_course", "Canvas Career cannot be set without the feature flag enabled");
            }
        } else if !raw_hc.is_empty()
            && !flag_enabled(&call, ContextRef::Account(course.account_id), "horizon_course_setting")
                .await?
        {
            add_err(
                &mut errors,
                "horizon_course",
                "Canvas Career cannot be set without the feature flag enabled",
            );
        } else {
            let want_hc = param_to_bool(cm.get("horizon_course"))?;
            if !fields.horizon_course && want_hc {
                horizon_activated = true;
            }
            fields.horizon_course = want_hc;
        }
    }

    // `homeroom_course` and `enable_course_paces` mutual exclusion
    let cur_paces = get_yaml_val(&old_entries, "enable_course_paces")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let want_homeroom = if cm.contains_key("homeroom_course") {
        Some(param_to_bool(cm.get("homeroom_course"))?)
    } else {
        None
    };
    let want_paces = if cm.contains_key("enable_course_paces") {
        Some(param_to_bool(cm.get("enable_course_paces"))?)
    } else {
        None
    };
    let asked_homeroom = raw_cm.contains_key("homeroom_course") && param_to_bool(raw_cm.get("homeroom_course"))?;
    let asked_paces = raw_cm.contains_key("enable_course_paces") && param_to_bool(raw_cm.get("enable_course_paces"))?;
    let eff_homeroom = want_homeroom.unwrap_or(fields.homeroom_course);
    let eff_paces = want_paces.unwrap_or(cur_paces);
    if asked_homeroom && eff_paces {
        add_err(
            &mut errors,
            "homeroom_course",
            "Homeroom Course cannot be used with Course Pacing",
        );
    }
    if asked_paces && eff_homeroom {
        add_err(
            &mut errors,
            "enable_course_paces",
            "Course Pacing cannot be used with Homeroom Course",
        );
    }
    // the transitions only write the column and the setting (the rest of
    // their callbacks are statsd); turning paces off may remove pacing overrides
    let mut remove_pacing_overrides = false;
    let mut inline_pacing_removal: Vec<(i64, i64, String)> = Vec::new();
    if errors.is_empty() {
        if let Some(wh) = want_homeroom {
            if wh != fields.homeroom_course {
                audit_changes.insert("homeroom_course".into(), json!([fields.homeroom_course, wh]));
                fields.homeroom_course = wh;
            }
        }
        if let Some(wp) = want_paces {
            let old_v = get_yaml_val(&old_entries, "enable_course_paces");
            if old_v != Some(&YamlVal::Bool(wp)) {
                audit_changes.insert("enable_course_paces".into(), json!([yaml_to_json(old_v), wp]));
                set_yaml("enable_course_paces", Some(YamlVal::Bool(wp)));
            }
            // `remove_course_pacing_overrides_if_disabled`
            if cur_paces && !wp
                && flag_enabled(&call, ContextRef::Account(course.root_account_id), "course_pace_remove_overrides_on_disable").await?
            {
                if call.ctx.app.test_mode {
                    // `delay_if_production` runs the removal inline here
                    inline_pacing_removal = cdb::course_pacing_overrides(pool, course.id).await?;
                }
                remove_pacing_overrides = !call.ctx.app.test_mode;
            }
        }
    }
    // `sync_enrollments_from_homeroom` and `homeroom_course_id` are plain
    // attributes; only turning the sync on starts the homeroom sync job.
    if cm.contains_key("sync_enrollments_from_homeroom") {
        let b = param_to_bool(cm.get("sync_enrollments_from_homeroom"))?;
        if fields.sync_enrollments_from_homeroom != b {
            audit_changes.insert(
                "sync_enrollments_from_homeroom".into(),
                json!([fields.sync_enrollments_from_homeroom, b]),
            );
            fields.sync_enrollments_from_homeroom = b;
        }
    }
    if cm.contains_key("homeroom_course_id") {
        // the integer attribute casts `true`/`false` to 1/0, a blank or
        // non-numeric string (`/\A\s*[+-]?\d/`) to nil and anything else
        // with `to_i`; save raises past 8 bytes
        let numeric = |v: &str| {
            let t = v.trim_start();
            t.strip_prefix(['+', '-']).unwrap_or(t).starts_with(|c: char| c.is_ascii_digit())
        };
        let next = match cm.get("homeroom_course_id") {
            Some(Param::Bool(b)) => Some(i64::from(*b)),
            _ => match get_str("homeroom_course_id").filter(|v| numeric(v)) {
                None => None,
                Some(v) => {
                    let n = crate::api::paginate::ruby_to_i128(&v);
                    Some(i64::try_from(n).map_err(|_| {
                        Fallback::raised(
                            "ActiveModel::RangeError",
                            format!("{n} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
                        )
                    })?)
                }
            },
        };
        if fields.homeroom_course_id != next {
            audit_changes.insert("homeroom_course_id".into(), json!([fields.homeroom_course_id, next]));
            fields.homeroom_course_id = next;
        }
    }
    // `can_sync_with_homeroom?` after the save starts the homeroom sync job
    // and re-saves the course from the homeroom's dates
    let mut sync_home = None;
    if fields.sync_enrollments_from_homeroom && !fields.homeroom_course && course.sis_batch_id.is_none() {
        let linked = match fields.homeroom_course_id {
            Some(hid) => cdb::course_by_id(pool, hid).await?,
            None => None,
        };
        if linked.is_some_and(|h| h.homeroom_course && h.workflow_state != "deleted") {
            let account = course.account_id;
            let k5 = perm
                .ask(|p| p.inherited_setting(AccountId(account), "enable_as_k5_account", false).0)
                .await?;
            if k5 {
                sync_home = fields.homeroom_course_id;
            }
        }
    }
    if cm.contains_key("indexed") && can_manage_visibility {
        let b = param_to_bool(cm.get("indexed"))?;
        if fields.indexed != Some(b) {
            audit_changes.insert("indexed".into(), json!([fields.indexed, b]));
            fields.indexed = Some(b);
        }
    }
    if cm.contains_key("public_description") {
        let next = get_str("public_description");
        if fields.public_description != next {
            audit_changes.insert("public_description".into(), json!([fields.public_description, next]));
            fields.public_description = next;
        }
    }
    if cm.contains_key("turnitin_comments") {
        let next = get_str("turnitin_comments").filter(|_| !matches!(cm.get("turnitin_comments"), Some(Param::Null)));
        if fields.turnitin_comments != next {
            audit_changes.insert("turnitin_comments".into(), json!([fields.turnitin_comments, next]));
            fields.turnitin_comments = next;
        }
    }
    association_params(cm)?;
    if cm.contains_key("allow_student_wiki_edits") {
        let b = param_to_bool(cm.get("allow_student_wiki_edits"))?;
        if fields.allow_student_wiki_edits != Some(b) {
            audit_changes.insert("allow_student_wiki_edits".into(), json!([fields.allow_student_wiki_edits, b]));
            fields.allow_student_wiki_edits = Some(b);
        }
    }
    if cm.contains_key("allow_wiki_comments") {
        let b = param_to_bool(cm.get("allow_wiki_comments"))?;
        if fields.allow_wiki_comments != Some(b) {
            audit_changes.insert("allow_wiki_comments".into(), json!([fields.allow_wiki_comments, b]));
            fields.allow_wiki_comments = Some(b);
        }
    }
    if cm.contains_key("allow_student_organized_groups") {
        let b = param_to_bool(cm.get("allow_student_organized_groups"))?;
        if fields.allow_student_organized_groups != Some(b) {
            audit_changes.insert("allow_student_organized_groups".into(), json!([fields.allow_student_organized_groups, b]));
            fields.allow_student_organized_groups = Some(b);
        }
    }
    if cm.contains_key("open_enrollment") {
        let b = param_to_bool(cm.get("open_enrollment"))?;
        if fields.open_enrollment != Some(b) {
            audit_changes.insert("open_enrollment".into(), json!([fields.open_enrollment, b]));
            fields.open_enrollment = Some(b);
        }
    }
    if cm.contains_key("show_announcements_on_home_page") {
        let b = param_to_bool(cm.get("show_announcements_on_home_page"))?;
        if fields.show_announcements_on_home_page != Some(b) {
            audit_changes.insert("show_announcements_on_home_page".into(), json!([fields.show_announcements_on_home_page, b]));
            fields.show_announcements_on_home_page = Some(b);
        }
    }
    if cm.contains_key("home_page_announcement_limit") {
        let raw_lim = get_str("home_page_announcement_limit").unwrap_or_default();
        // the integer column casts with `String#to_i`; nothing checks the range
        let next: Option<i32> = if raw_lim.is_empty() {
            None
        } else {
            Some(integer_column(crate::api::paginate::ruby_to_i(&raw_lim), "home_page_announcement_limit")?)
        };
        if fields.home_page_announcement_limit != next {
            audit_changes.insert("home_page_announcement_limit".into(), json!([fields.home_page_announcement_limit, next]));
            fields.home_page_announcement_limit = next;
        }
    }
    if can_manage_storage {
        // `storage_quota_mb=` is `val.to_i.decimal_megabytes`; both go through `storage_quota=`
        let raw = match (get_str("storage_quota_mb"), get_str("storage_quota")) {
            (Some(mb), _) => Some(crate::api::paginate::ruby_to_i(&mb) as f64 * 1_000_000.0),
            (None, Some(q)) => Some(ruby_to_f(&q)),
            (None, None) => None,
        };
        if let Some(val) = raw {
            let account_default = chain.iter().find_map(|a| a.default_storage_quota).unwrap_or(500_000_000);
            let next = storage_quota_value(val, account_default)?;
            if fields.storage_quota != next {
                audit_changes.insert("storage_quota".into(), json!([fields.storage_quota, next]));
                fields.storage_quota = next;
            }
        }
    }
    if can_manage_sis && cm.contains_key("integration_id") {
        let iid = get_str("integration_id").filter(|s| !s.is_empty());
        if fields.integration_id != iid {
            audit_changes.insert("integration_id".into(), json!([fields.integration_id, iid]));
            fields.integration_id = iid;
        }
    }
    if cm.contains_key("course_format") {
        // `changed_settings` sees the value given; `assert_defaults` then
        // clears a format it doesn't know
        let given = get_str("course_format").filter(|s| !s.is_empty());
        let old_v = yaml_to_json(get_yaml_val(&old_entries, "course_format"));
        let new_v = given.clone().map_or(Value::Null, Value::String);
        if old_v != new_v {
            audit_changes.insert("course_format".into(), json!([old_v, new_v]));
        }
        let cf = given.filter(|v| matches!(v.as_str(), "on_campus" | "online" | "blended"));
        set_yaml("course_format", cf.map(YamlVal::Str));
    }

    // YAML boolean settings permitted in `course_params`
    for &(param_name, yaml_key) in &[
        ("hide_final_grades", "hide_final_grade"),
        ("hide_distribution_graphs", "hide_distribution_graphs"),
        ("hide_sections_on_course_users_page", "hide_sections_on_course_users_page"),
        ("allow_student_forum_attachments", "allow_student_forum_attachments"),
        ("allow_student_discussion_topics", "allow_student_discussion_topics"),
        ("allow_student_discussion_editing", "allow_student_discussion_editing"),
        ("show_total_grade_as_points", "show_total_grade_as_points"),
        ("usage_rights_required", "usage_rights_required"),
        ("restrict_student_past_view", "restrict_student_past_view"),
        ("restrict_student_future_view", "restrict_student_future_view"),
        ("restrict_quantitative_data", "restrict_quantitative_data"),
        ("public_syllabus", "public_syllabus"),
        ("public_syllabus_to_auth", "public_syllabus_to_auth"),
        ("syllabus_course_summary", "syllabus_course_summary"),
        ("filter_speed_grader_by_student_group", "filter_speed_grader_by_student_group"),
        ("default_student_gradebook_view", "default_student_gradebook_view"),
    ] {
        if cm.contains_key(param_name) {
            let b = param_to_bool(cm.get(param_name))?;
            set_yaml(yaml_key, Some(YamlVal::Bool(b)));
            let old_v = yaml_to_json(get_yaml_val(&old_entries, yaml_key));
            let new_v = json!(b);
            if old_v != new_v {
                audit_changes.insert(yaml_key.into(), json!([old_v, new_v]));
            }
        }
    }

    // `apply_custom_visibility_configuration` for each customizable permission
    if !custom_visibility.is_empty() {
        const LEVELS: [&str; 3] = ["course", "institution", "public"];
        let course_vis = if fields.is_public == Some(true) {
            "public"
        } else if new_is_public_to_auth {
            "institution"
        } else {
            "course"
        };
        let course_level = LEVELS.iter().position(|l| *l == course_vis).unwrap_or(0);
        for (key, visibility) in &custom_visibility {
            let finals: Vec<(&str, Option<YamlVal>)> = if visibility == "inherit" {
                if *key == "syllabus" {
                    vec![("public_syllabus", None), ("public_syllabus_to_auth", None)]
                } else {
                    vec![("files_visibility", None)]
                }
            } else {
                // `key_level < course_level` on an unknown level compares nil
                let Some(key_level) = LEVELS.iter().position(|l| l == visibility) else {
                    return Err(Fallback::nil_method("<"));
                };
                if *key == "syllabus" {
                    // `flex: :looser` can't go tighter than the course
                    let v = if key_level < course_level { course_vis } else { visibility.as_str() };
                    vec![
                        ("public_syllabus", Some(YamlVal::Bool(v == "public"))),
                        ("public_syllabus_to_auth", Some(YamlVal::Bool(v == "institution"))),
                    ]
                } else {
                    vec![("files_visibility", Some(YamlVal::Str(visibility.clone())))]
                }
            };
            for (k, v) in finals {
                // `changed_settings` compares the final settings with the old ones
                let old_v = yaml_to_json(get_yaml_val(&old_entries, k));
                let new_v = yaml_to_json(v.as_ref());
                if old_v == new_v {
                    audit_changes.remove(k);
                } else {
                    audit_changes.insert(k.into(), json!([old_v, new_v]));
                }
                set_yaml(k, v);
            }
        }
    }

    let post_manually_opt = if cm.contains_key("post_manually") {
        Some(param_to_bool(cm.get("post_manually"))?)
    } else {
        None
    };

    // If a mixed `course[event]` / `offer` was provided alongside fields, validate and plan the transition now
    let mut mixed_event_audit: Option<&'static str> = None;
    if let Some(ev) = mixed_event {
        let domain_chain = cdb::account_chain(pool, call.ctx.domain_root_account.id).await?;
        let domain_root_settings =
            Settings::parse(domain_chain.last().and_then(|a| a.settings.as_deref()));
        if domain_root_settings.truthy("require_confirmed_email")
            && !cdb::user_has_active_email(pool, me).await?
        {
            return render_unverified_error(&call, api_req || accept_json, headers_opt.as_ref()).await;
        }
        let perm_right = match ev {
            "offer" | "claim" => Some("manage_courses_publish"),
            "conclude" | "complete" => Some("manage_courses_conclude"),
            "delete" | "undelete" => Some("delete"),
            _ => None,
        };
        if let Some(right) = perm_right {
            let allowed = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
                .await?;
            if !allowed {
                return Ok(unauthorized(&call));
            }
        }
        let norm_ev = if ev == "conclude" { "complete" } else { ev };
        let is_non_event = matches!(
            (norm_ev, course.workflow_state.as_str()),
            ("offer", "available")
                | ("claim", "claimed")
                | ("complete", "completed")
                | ("delete", "deleted")
        );
        if !is_non_event {
            match norm_ev {
                "claim" => {
                    if cdb::course_has_graded_student_submissions(pool, course.id).await? {
                        return Ok(call.error(ApiError::Json(
                            StatusCode::BAD_REQUEST,
                            json!({
                                "errors": {
                                    "workflow_state": [{
                                        "attribute": "workflow_state",
                                        "message": "Course cannot be unpublished if student submissions exist.",
                                        "type": "Course cannot be unpublished if student submissions exist."
                                    }]
                                }
                            }),
                        )));
                    }
                    if !matches!(course.workflow_state.as_str(), "created" | "available" | "completed") {
                        return render_event_halt(
                            &call,
                            course.id,
                            "claim",
                            &course.workflow_state,
                            api_req,
                            headers_opt.as_ref(),
                            accept_json,
                        );
                    }
                    fields.workflow_state = "claimed".to_string();
                    mixed_event_audit = Some("claimed");
                }
                "offer" => {
                    if !matches!(course.workflow_state.as_str(), "created" | "claimed" | "completed") {
                        return render_event_halt(
                            &call,
                            course.id,
                            "offer",
                            &course.workflow_state,
                            api_req,
                            headers_opt.as_ref(),
                            accept_json,
                        );
                    }
                    // `do_offer` runs before the course saves
                    // write-safety: invites only uninvited students; Rails' rerun finds none
                    invite_uninvited_students(&call, course.id).await?;
                    fields.workflow_state = "available".to_string();
                    mixed_event_audit = Some("published");
                }
                "undelete" => {
                    if course.workflow_state != "deleted" {
                        return render_event_halt(
                            &call,
                            course.id,
                            "undelete",
                            &course.workflow_state,
                            api_req,
                            headers_opt.as_ref(),
                            accept_json,
                        );
                    }
                    fields.workflow_state = "claimed".to_string();
                    mixed_event_audit = Some("restored");
                }
                // `process_event`'s `update_attribute` saves mid-update
                "complete" | "delete" | "unconclude" if transitions(norm_ev, &course.workflow_state) => {
                    let source = if api_req { "api" } else { "manual" };
                    let now = call.ctx.clock.now_naive();
                    match norm_ev {
                        "complete" => {
                            conclude_course(&call, &course, me, source, false).await?;
                            fields.workflow_state = "completed".into();
                            if course.conclude_at.is_none() {
                                audit_changes.insert("conclude_at".into(), json!([fmt_dt(Some(now)), fmt_dt(fields.conclude_at)]));
                            }
                        }
                        "delete" => {
                            delete_course(&call, &course, me, source, false).await?;
                            fields.workflow_state = "deleted".into();
                        }
                        _ => {
                            let mut tx = pool.begin().await?;
                            cdb::unconclude_course_in_tx(&mut tx, course.id, now).await?;
                            tx.commit().await?;
                            fields.workflow_state = "available".into();
                            invalidate_enrollment_states = true;
                        }
                    }
                }
                _ => {
                    return render_event_halt(&call, course.id, norm_ev, &course.workflow_state, api_req, headers_opt.as_ref(), accept_json);
                }
            }
        }
    }

    if csp_save.is_some() {
        // `disable_csp!`/`inherit_csp!` `save!` the course mid-update: its
        // validation clears the errors added so far and raises on its own,
        // and `changes` later holds only what changed after that save
        let pre_csp = ["template", "sis_source_id"];
        let invalid: Vec<String> = pre_csp
            .iter()
            .filter_map(|a| errors.get(*a).and_then(Value::as_array).map(|l| (a, l)))
            .flat_map(|(a, l)| {
                let human = if *a == "template" { "Template" } else { "Sis source" };
                l.iter().filter_map(move |e| e["message"].as_str().map(|m| format!("{human} {m}")))
            })
            .collect();
        if !invalid.is_empty() {
            return Err(Fallback::raised("ActiveRecord::RecordInvalid", format!("Validation failed: {}", invalid.join(", "))));
        }
        errors.remove("grade_passback_setting");
        for col in ["group_weighting_scheme", "enrollment_term_id", "grade_passback_setting", "sis_source_id", "template"] {
            audit_changes.remove(col);
        }
        if fields.grading_standard_id == grading_standard_pre_csp {
            audit_changes.remove("grading_standard_id");
        } else {
            audit_changes.insert("grading_standard_id".into(), json!([grading_standard_pre_csp, fields.grading_standard_id]));
        }
    }
    for attr in too_long {
        push_too_long(&mut errors, attr);
    }
    // `validates_locale allow_nil: true`: inclusion in `I18n.available_locales`, when changed
    if let Some(l) = fields.locale.as_deref()
        && fields.locale != course.locale
        && !crate::api::locale::available(l)
    {
        errors.insert(
            "locale".into(),
            json!([{ "attribute": "locale", "message": "is not included in the list", "type": "inclusion" }]),
        );
    }
    if csp_save.is_some() && !errors.is_empty() {
        // the `disable_csp!` `save!` already wrote what was assigned
        // before it; the failed save that follows keeps that write
        let mut saved = unchanged_fields.clone();
        saved.account_id = fields.account_id;
        saved.root_account_id = fields.root_account_id;
        saved.template = fields.template;
        saved.sis_source_id = fields.sis_source_id.clone();
        saved.enrollment_term_id = fields.enrollment_term_id;
        saved.group_weighting_scheme = fields.group_weighting_scheme.clone();
        saved.grade_passback_setting = fields.grade_passback_setting.clone();
        saved.grading_standard_id = grading_standard_pre_csp;
        let early = yaml_entries.iter().filter(|(key, _)| {
            matches!(key, YamlVal::Symbol(k) if k == "csp_disabled" || PRE_CSP_SETTINGS.contains(&k.as_str()))
                || old_entries.iter().any(|(old, _)| old == key)
        }).cloned().collect();
        saved.settings_yaml = yaml::encode(&YamlVal::Hash(early));
        saved.updated_at = call.ctx.clock.now_naive();
        let mut tx = pool.begin().await?;
        cdb::update_course_full(&mut tx, course.id, &saved).await?;
        tx.commit().await?;
    }
    if !errors.is_empty() {
        // the announcement lock and the pace publish jobs come before the
        // failed save
        if lock_announcements_now || !republish_paces.is_empty() {
            let now = call.ctx.clock.now_naive();
            let mut tx = pool.begin().await?;
            if lock_announcements_now {
                cdb::lock_course_announcements(&mut tx, course.id, now).await?;
            }
            republish_course_paces(&mut tx, pool, &republish_paces, now).await?;
            tx.commit().await?;
        }
        if !api_req && !accept_json {
            return render_web_update_redirect(
                &call,
                course.id,
                headers_opt.as_ref(),
                "error",
                "There was an error saving the changes to the course",
                false,
            );
        }
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": errors }),
        )));
    }
    // `changed_settings`: the column changes, then each of
    // `Course.settings_options` whose raw stored value changed, in order
    let settings_keys = super::settings::COURSE_SETTINGS_ORDER;
    audit_changes.retain(|k, _| !settings_keys.contains(&k.as_str()));
    order_by_assignment(&mut audit_changes, cm, api_req);
    for key in settings_keys {
        // set by `before_save` callbacks, after `changes` was taken
        if matches!(*key, "syllabus_updated_at" | "syllabus_master_template_id") {
            continue;
        }
        let old_v = super::settings::yaml_to_json(get_yaml_val(&old_entries, key));
        let new_v = super::settings::yaml_to_json(get_yaml_val(&yaml_entries, key));
        if old_v != new_v {
            audit_changes.insert((*key).into(), json!([old_v, new_v]));
        }
    }
    // `@changed_settings`: the raw stored value changed
    let access_changed: Vec<&str> = ["restrict_student_future_view", "restrict_student_past_view"]
        .into_iter()
        .filter(|k| moving || get_yaml_val(&old_entries, k) != get_yaml_val(&yaml_entries, k))
        .collect();
    if csp_save.is_some() {
        // `disable_csp!`'s `save!` ran before the attributes assigned after
        // it, so `csp_disabled` sits after the keys set up to then
        let csp_key = YamlVal::Symbol("csp_disabled".into());
        if !old_entries.iter().any(|(k, _)| *k == csp_key)
            && let Some(i) = yaml_entries.iter().position(|(k, _)| *k == csp_key)
        {
            let entry = yaml_entries.remove(i);
            let at = yaml_entries
                .iter()
                .rposition(|(k, _)| {
                    old_entries.iter().any(|(o, _)| o == k)
                        || matches!(k, YamlVal::Symbol(s) if PRE_CSP_SETTINGS.contains(&s.as_str())
                            && !(csp_late_color && s == "course_color"))
                })
                .map_or(0, |j| j + 1);
            yaml_entries.insert(at, entry);
        }
    }
    // the Hash-typed serialized column stores its default `{}` as NULL
    fields.settings_yaml = if yaml_entries.is_empty() {
        String::new()
    } else {
        yaml::encode(&YamlVal::Hash(yaml_entries))
    };
    // `assert_defaults` on save (after `changes` was taken, so not audited)
    fields.allow_student_wiki_edits =
        Some(fields.default_wiki_editing_roles.as_deref().unwrap_or("").split(',').any(|r| r == "students"));
    let now = call.ctx.clock.now_naive();
    fields.updated_at = now;
    let event_source = if api_req { "api" } else { "manual" };

    // `LinkedAttachmentHandler` on `syllabus_body`, planned before any write
    let syllabus_associations = if syllabus_changed {
        let owner = crate::user_content::Owner {
            class: "Course",
            id: Some(course.id),
            context: Some(("Course", course.id)),
            root_account_id: Some(course.root_account_id),
            concern: Some("syllabus_body"),
        };
        Some(
            crate::user_content::plan_associations(
                &crate::user_content::Req::from(&call),
                fields.syllabus_body.as_deref(),
                &owner,
                Some(me),
            )
            .await?,
        )
    } else {
        None
    };
    let horizon_default_shard = if horizon_activated {
        Some(canvas_db::default_shard_id(pool).await?)
    } else {
        None
    };
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    if lock_announcements_now {
        cdb::lock_course_announcements(&mut tx, course.id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(ev_type) = mixed_event_audit {
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let inserted = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: course.account_id,
                course_id: course.id,
                data_json: "{}",
                event_source,
                event_type: ev_type,
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback::AFTER_WRITE);
        }
    }
    if let Some(pm) = post_manually_opt {
        cdb::upsert_course_post_policy(&mut tx, course.id, pm, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(bp) = &blueprint {
        apply_blueprint(&mut tx, &course, bp, now).await?;
    }

    republish_course_paces(&mut tx, pool, &republish_paces, now).await.map_err(Fallback::after_write)?;
    let nothing_changed = {
        let mut f = fields.clone();
        f.updated_at = unchanged_fields.updated_at;
        f.allow_student_wiki_edits = unchanged_fields.allow_student_wiki_edits;
        f == unchanged_fields
    };
    if !nothing_changed {
        cdb::update_course_full(&mut tx, course.id, &fields)
            .await
            .map_err(Fallback::after_write)?;
    }
    let mut gained_roots = Vec::new();
    if moving {
        let old: Vec<_> = cdb::account_chain(pool, course.account_id).await?.iter().map(|a| a.id).collect();
        let users = cdb::move_course_accounts(
            &mut tx, course.id, destination_root, &old, &target_chain, &role_changes, now,
        ).await?;
        for user in users {
            let gained = cdb::sync_user_account_associations(&mut tx, user, false, now).await?;
            if gained > 0 {
                gained_roots.push((user, gained));
            }
        }
    }
    if syllabus_changed && syllabus_versioning {
        save_syllabus_versions_in(&mut tx, course.id, course.syllabus_body.as_deref(), me, &version_leading, now, &audit_zone).await?;
    }
    // `touch_content_if_public_visibility_changed(changes)`: either key
    // present in `changed_settings`, even a nil-to-false change
    if audit_changes.contains_key("is_public") || audit_changes.contains_key("is_public_to_auth_users") {
        // `wiki.touch` creates the course's wiki if it has none
        let name = fields.name.as_deref().unwrap_or("");
        let wiki_id = cdb::ensure_course_wiki_in_tx(&mut tx, course.id, name, course.root_account_id, now)
            .await
            .map_err(Fallback::after_write)?;
        cdb::touch_course_public_content(&mut tx, course.id, Some(wiki_id), now)
            .await
            .map_err(Fallback::after_write)?;
    }

    if update_default_pages {
        // `@course.wiki` creates the wiki it reads the pages from
        let name = fields.name.as_deref().unwrap_or("");
        let wiki_id = cdb::ensure_course_wiki_in_tx(&mut tx, course.id, name, course.root_account_id, now)
            .await
            .map_err(Fallback::after_write)?;
        cdb::resave_wiki_page_roles(&mut tx, wiki_id, &wiki_role_pages, fields.default_wiki_editing_roles.as_deref(), now)
            .await
            .map_err(Fallback::after_write)?;
    }
    remove_empty_changes(&mut audit_changes);
    // ActiveRecord lists dates read by the enrollment checks first, then
    // assigned attributes. The homeroom setter runs after the sync flag.
    if new_syllabus.is_some() || sync_home.is_some() || mixed_event.is_some() {
        let mut ordered = Map::new();
        for key in ["conclude_at", "sync_enrollments_from_homeroom"].into_iter().chain(cm.keys().map(String::as_str)) {
            if let Some(value) = audit_changes.shift_remove(key) {
                ordered.insert(key.into(), value);
            }
        }
        ordered.extend(audit_changes);
        audit_changes = ordered;
    }
    if !audit_changes.is_empty() {
        // ActiveSupport JSON escapes HTML entities
        let audit_data = Value::Object(audit_changes)
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let inserted = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: fields.account_id,
                course_id: course.id,
                data_json: &audit_data,
                event_source,
                event_type: "updated",
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback::AFTER_WRITE);
        }
    }
    cdb::touch_user(&mut tx, me, now)
        .await
        .map_err(Fallback::after_write)?;
    // `Course#update_enrollments_later` -> `update_enrolled_users` (after commit)
    let mut touch_enrolled = fields.name != course.name
        || fields.course_code != course.course_code
        || fields.start_at != course.start_at
        || fields.conclude_at != course.conclude_at
        || fields.enrollment_term_id != course.enrollment_term_id
        || fields.workflow_state != course.workflow_state;
    if let Some(default_shard) = horizon_default_shard {
        let shard_id = shard_id_from_default(default_shard);
        let root_gid = if default_shard == 0 {
            course.root_account_id
        } else {
            default_shard * canvas_core::id::IDS_PER_SHARD + course.root_account_id
        };
        let course_gid = if default_shard == 0 {
            course.id
        } else {
            default_shard * canvas_core::id::IDS_PER_SHARD + course.id
        };
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "Course",
            course.id,
            "ingest_horizon_content",
        ));
        let opts = RubyOptions {
            strand: Strand::N(
                "horizon_content_discovery".into(),
                Some(root_gid.to_string()),
            ),
            singleton: Some(format!("horizon_content_discovery:{course_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        ruby_jobs::enqueue(&mut *tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if remove_pacing_overrides {
        enqueue_remove_pacing_overrides(&mut *tx, pool, course.id, course.root_account_id, now).await?;
    }
    if disable_cr && !call.ctx.app.test_mode {
        enqueue_release_mastery_paths(&mut *tx, pool, course.id, course.root_account_id, now).await?;
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    for (user, gained) in gained_roots {
        crate::routes::users::sync_new_roots(&call, user, gained).await.map_err(Fallback::after_write)?;
    }
    for (wid, id, rename, version, blueprint) in wiki_callbacks {
        use canvas_db::pages_store as pages;
        let Some(mut page) = pages::find_page_by_id(pool, wid, id, true).await? else { continue };
        let mut conn = pool.acquire().await?;
        if rename {
            if let Some(title) = crate::routes::pages::unique_page_title(
                &mut conn, "Course", course.id, page.title.clone().unwrap_or_default(), Some(id),
            ).await? {
                pages::update_wiki_page_title_only(&mut conn, id, &title, now).await?;
                page.title = Some(title);
                page.revised_at = Some(now);
            }
        }
        if version || rename {
            let lead = ["wiki_id", "context_id", "context_type", "url", "publish_at", "title", "revised_at", "body"];
            let text = crate::routes::pages::json::page_version_yaml(&mut conn, &page, false, &lead, &audit_zone)
                .await.map_err(Fallback::after_write)?;
            pages::insert_version(&mut conn, id, &text, now).await?;
        }
        drop(conn);
        if blueprint {
            canvas_db::master_courses::mark_downstream_raw(pool, "WikiPage", id, &["editing_roles"], now).await?;
        }
    }
    if disable_cr && call.ctx.app.test_mode {
        release_mastery_paths_inline(pool, course.id, fields.root_account_id, &audit_zone, now)
            .await.map_err(Fallback::after_write)?;
    }
    if !inline_pacing_removal.is_empty() {
        let zone = crate::time_parse::request_zone(&call.ctx).await.map_err(Fallback::after_write)?;
        remove_pacing_overrides_inline(pool, course.id, course.root_account_id, &inline_pacing_removal, &zone, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(bp) = &blueprint {
        if let Some(ref tpl) = bp.existing {
            if bp.destroy_subscriptions {
                let shard = canvas_db::master_courses::default_shard_label(pool).await?;
                canvas_db::master_courses::destroy_subscriptions_for_template(
                    pool, tpl.id, &shard, now,
                )
                .await?;
            }
            if bp.sync_default_restrictions {
                let old_default =
                    canvas_db::master_courses::Restrictions::parse_or_empty(tpl.default_restrictions.as_deref());
                let new_default = canvas_db::master_courses::Restrictions::from_bools(bp.restrictions.clone());
                let old_by_type = canvas_db::master_courses::parse_restrictions_by_type(
                    tpl.default_restrictions_by_type.as_deref(),
                )
                .unwrap_or_default();
                let new_by_type: Vec<(String, canvas_db::master_courses::Restrictions)> = match &bp.by_type {
                    Some(v) => v
                        .iter()
                        .map(|(k, r)| {
                            (
                                k.clone(),
                                canvas_db::master_courses::Restrictions::from_bools(r.clone()),
                            )
                        })
                        .collect(),
                    None => old_by_type.clone(),
                };
                canvas_db::master_courses::sync_default_restrictions(
                    pool,
                    tpl.id,
                    bp.use_by_type,
                    bp.use_by_type != tpl.use_default_restrictions_by_type,
                    &old_default,
                    &new_default,
                    old_default != new_default,
                    &old_by_type,
                    &new_by_type,
                    old_by_type != new_by_type,
                    now,
                )
                .await?;
            }
        }
    }
    if syllabus_changed {
        canvas_db::master_courses::mark_downstream_raw(
            pool,
            "Course",
            course.id,
            &["syllabus_body"],
            now,
        )
        .await?;
    }
    // `update_final_scores_on_weighting_scheme_change`: `recompute_student_scores`
    // runs inline outside production (`delay_if_production`)
    if fields.group_weighting_scheme != course.group_weighting_scheme {
        let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course.id).await?;
        canvas_db::grade_calculator::recompute_final_score(pool, &students, course.id, now, Default::default())
            .await?;
    }
    if let Some(a) = &syllabus_associations {
        a.apply(&crate::user_content::Req::from(&call), course.id).await?;
    }
    if let Some(home) = sync_home {
        let changed = sync_homeroom(&call, course.id, home, false, me, now, Some(&fields))
            .await.map_err(Fallback::after_write)?;
        invalidate_enrollment_states |= changed;
        touch_enrolled |= changed;
    }
    if touch_enrolled {
        cdb::touch_course_enrollments_and_users(pool, course.id, now).await?;
    }
    if invalidate_enrollment_states {
        recalculate_course_enrollment_states(pool, course.id, now).await.map_err(Fallback::after_write)?;
    }
    if !access_changed.is_empty() {
        recalculate_course_access(pool, course.id, &access_changed, now).await.map_err(Fallback::after_write)?;
    }

    render_course_update_success(&call, course.id, me, api_req, headers_opt.as_ref(), accept_json).await.map_err(Fallback::after_write)
}

/// simply_versioned on a syllabus change: the original (old body) version
/// when the course has none yet, then the new one; `keep: 5`.
pub(super) async fn save_syllabus_versions(
    conn: &mut canvas_db::PgConnection,
    course_id: i64,
    old_body: Option<&str>,
    user_id: i64,
    leading: &[&str],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    save_syllabus_versions_in(conn, course_id, old_body, user_id, leading, now, &crate::routes::calendar::tz::CalTz::utc()).await
}

pub(super) async fn save_syllabus_versions_in(
    conn: &mut canvas_db::PgConnection,
    course_id: i64,
    old_body: Option<&str>,
    user_id: i64,
    leading: &[&str],
    now: NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<(), Fallback> {
    let row = cdb::course_version_row(conn, course_id).await?;
    let attachments = canvas_db::assignment_versions::attachment_association_rows(&mut *conn, "Course", course_id).await?;
    if !row.has_versions && old_body.is_some_and(|b| !b.is_empty()) {
        // `versions.create` directly: no `on_create` user_id, no versioned associations
        let original = course_version_yaml(&row, old_body, None, leading, zone, None)?;
        cdb::insert_course_version(conn, course_id, &original, 5, now).await?;
    }
    let current = course_version_yaml(&row, row.syllabus_body.as_deref(), Some(user_id), leading, zone, Some(attachments))
        .map_err(crate::api::Fallback::after_write)?;
    cdb::insert_course_version(conn, course_id, &current, 5, now).await?;
    Ok(())
}

/// `attributes.except(...)` (ActiveRecord lists the attributes an action read
/// or wrote first), plus `user_id` from the `on_create` hook.
fn course_version_yaml(
    r: &cdb::CourseVersionRow,
    body: Option<&str>,
    user_id: Option<i64>,
    leading: &[&str],
    zone: &crate::routes::calendar::tz::CalTz,
    associations: Option<Vec<Vec<(String, YamlVal)>>>,
) -> Result<String, Fallback> {
    let s = |v: &Option<String>| v.clone().map_or(YamlVal::Nil, YamlVal::Str);
    let b = |v: Option<bool>| v.map_or(YamlVal::Nil, YamlVal::Bool);
    let i = |v: Option<i32>| v.map_or(YamlVal::Nil, |n| YamlVal::Int(n as i64));
    let settings = match r.settings.as_deref().filter(|x| !x.trim().is_empty()) {
        None => YamlVal::Nil,
        Some(raw) => crate::api::raised::yaml(raw)?,
    };
    // column order; `leading` names the attributes the action touched first
    let pairs: Vec<(&str, YamlVal)> = vec![
        ("name", s(&r.name)),
        ("group_weighting_scheme", s(&r.group_weighting_scheme)),
        ("start_at", r.start_at.map_or(YamlVal::Nil, canvas_db::assignment_versions::yaml_time)),
        ("conclude_at", r.conclude_at.map_or(YamlVal::Nil, canvas_db::assignment_versions::yaml_time)),
        ("is_public", b(r.is_public)),
        ("allow_student_wiki_edits", b(r.allow_student_wiki_edits)),
        ("show_public_context_messages", b(r.show_public_context_messages)),
        ("syllabus_body", body.map_or(YamlVal::Nil, |x| YamlVal::Str(x.to_string()))),
        ("allow_student_forum_attachments", b(r.allow_student_forum_attachments)),
        ("default_wiki_editing_roles", s(&r.default_wiki_editing_roles)),
        ("allow_student_organized_groups", b(r.allow_student_organized_groups)),
        ("course_code", s(&r.course_code)),
        ("default_view", s(&r.default_view)),
        ("open_enrollment", b(r.open_enrollment)),
        ("tab_configuration", r.tab_configuration.as_deref().map(crate::api::raised::yaml).transpose()?.unwrap_or(YamlVal::Nil)),
        ("allow_wiki_comments", b(r.allow_wiki_comments)),
        ("turnitin_comments", s(&r.turnitin_comments)),
        ("self_enrollment", b(r.self_enrollment)),
        ("license", s(&r.license)),
        ("restrict_enrollments_to_course_dates", b(r.restrict_enrollments_to_course_dates)),
        ("locale", s(&r.locale)),
        ("settings", settings),
        ("public_description", s(&r.public_description)),
        ("self_enrollment_code", s(&r.self_enrollment_code)),
        ("self_enrollment_limit", i(r.self_enrollment_limit)),
        ("time_zone", s(&r.time_zone)),
        ("show_announcements_on_home_page", b(r.show_announcements_on_home_page)),
        ("home_page_announcement_limit", i(r.home_page_announcement_limit)),
        ("grade_passback_setting", s(&r.grade_passback_setting)),
        ("template", b(r.template)),
        ("homeroom_course", b(r.homeroom_course)),
        ("sync_enrollments_from_homeroom", b(r.sync_enrollments_from_homeroom)),
        ("horizon_course", b(r.horizon_course)),
        ("content_library", b(r.content_library)),
    ];
    let mut attrs = canvas_db::assignment_versions::RowAttrs::from_parts(
        "courses", 0, pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), associations,
    );
    attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    let mut text = attrs.version_yaml(leading);
    // A course version can have only one timestamp. Psych only anchors
    // Time.zone if another timestamp refers to the same zone.
    if !text.contains("\n  zone: *1\n") {
        text = text.replacen("\n  zone: &1 !ruby/object:", "\n  zone: !ruby/object:", 1);
    }
    if let Some(u) = user_id {
        text.push_str(&format!("user_id: {u}\n"));
    }
    Ok(text)
}

/// Attributes courses#update touches before a syllabus version is written.
const UPDATE_VERSION_LEADING: &[&str] = &["group_weighting_scheme", "syllabus_body", "conclude_at", "name", "start_at"];
/// The same for a claimed (unpublished) course.
const CLAIMED_VERSION_LEADING: &[&str] = &["group_weighting_scheme", "syllabus_body", "start_at", "conclude_at", "name"];
/// Attributes `restore_version` touches first.
pub(super) const RESTORE_VERSION_LEADING: &[&str] =
    &["syllabus_body", "group_weighting_scheme", "allow_student_wiki_edits", "default_view", "template", "locale"];

/// `MasterCourses::LOCK_TYPES`
const BLUEPRINT_LOCK_TYPES: &[&str] = &["content", "settings", "points", "due_dates", "availability_dates", "state"];
/// `MasterCourses::RESTRICTED_OBJECT_TYPES`
const BLUEPRINT_OBJECT_TYPES: &[&str] =
    &["Assignment", "Attachment", "DiscussionTopic", "Quizzes::Quiz", "WikiPage", "CoursePace"];

type Restrictions = Vec<(String, bool)>;

/// The full-course template write courses#update makes for `blueprint` and
/// `blueprint_restrictions*` (the controller's pre-save block).
struct BlueprintPlan {
    existing: Option<cdb::BlueprintTemplateRow>,
    active: bool,
    restrictions: Restrictions,
    use_by_type: bool,
    by_type: Option<Vec<(String, Restrictions)>>,
    /// false: a state change only, which leaves the stored columns alone
    restrictions_changed: bool,
    destroy_subscriptions: bool,
    sync_default_restrictions: bool,
}

enum BlueprintPlanResult {
    Unauthorized,
    Ok {
        plan: Option<BlueprintPlan>,
        errors: Vec<(&'static str, String)>,
    },
}

fn restrictions_param(p: &Param) -> Result<Restrictions, ()> {
    let Param::Hash(h) = p else {
        return Err(());
    };
    let mut out = Vec::new();
    for (k, v) in h {
        if !BLUEPRINT_LOCK_TYPES.contains(&k.as_str()) {
            return Err(());
        }
        let b = param_to_bool(Some(v)).map_err(|_| ())?;
        out.push((k.clone(), b));
    }
    Ok(out)
}

/// `serialize :default_restrictions, type: Hash`, as a Ruby Hash with symbol keys.
fn restrictions_yaml(r: &Restrictions) -> YamlVal {
    YamlVal::Hash(r.iter().map(|(k, v)| (YamlVal::Symbol(k.clone()), YamlVal::Bool(*v))).collect())
}

fn parse_restrictions(raw: Option<&str>) -> Restrictions {
    let parsed = canvas_db::master_courses::Restrictions::parse_or_empty(raw);
    parsed
        .entries
        .into_iter()
        .map(|(k, v)| (k, v.is_truthy()))
        .collect()
}

fn parse_stored_by_type(raw: Option<&str>) -> Vec<(String, Restrictions)> {
    let parsed = canvas_db::master_courses::parse_restrictions_by_type(raw).unwrap_or_default();
    parsed
        .into_iter()
        .map(|(k, r)| {
            let v: Restrictions = r
                .entries
                .into_iter()
                .map(|(rk, rv)| (rk, rv.is_truthy()))
                .collect();
            (k, v)
        })
        .collect()
}

fn same_restrictions(a: &Restrictions, b: &Restrictions) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

fn same_by_type(a: &[(String, Restrictions)], b: &[(String, Restrictions)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, ra)| b.iter().any(|(kb, rb)| kb == k && same_restrictions(ra, rb)))
}

async fn plan_blueprint(
    pool: &canvas_db::PgPool,
    perm: &mut Perm<'_>,
    course: &cdb::CourseFull,
    me: i64,
    cm: &indexmap::IndexMap<String, Param>,
) -> Result<BlueprintPlanResult, Fallback> {
    let keys = ["blueprint_restrictions", "use_blueprint_restrictions_by_object_type", "blueprint_restrictions_by_object_type"];
    if !cm.contains_key("blueprint") && !keys.iter().any(|k| cm.contains_key(*k)) {
        return Ok(BlueprintPlanResult::Ok { plan: None, errors: Vec::new() });
    }
    let existing = cdb::full_blueprint_template(pool, course.id).await?;
    let is_master = existing.as_ref().is_some_and(|t| t.workflow_state != "deleted");
    let mut active = is_master;
    let mut state_changed = false;
    let mut destroy_subscriptions = false;
    let mut errors: Vec<(&'static str, String)> = Vec::new();
    let account = course.account_id;
    let mut can_master: Option<bool> = None;
    if cm.contains_key("blueprint") {
        let want = param_to_bool(cm.get("blueprint"))?;
        if want != is_master {
            let ok = can_manage_master_courses(perm, account, me).await?;
            can_master = Some(ok);
            if !ok {
                return Ok(BlueprintPlanResult::Unauthorized);
            }
            if want {
                let facts = cdb::blueprint_facts(pool, course.id).await?;
                if let Some(msg) = crate::master_courses::why_cant_i_enable_master_course(
                    is_master,
                    facts.is_child_course,
                    facts.has_real_students,
                    facts.has_observers,
                ) {
                    errors.push(("master_course", msg.to_string()));
                } else {
                    active = true;
                    state_changed = true;
                }
            } else {
                let facts = cdb::blueprint_facts(pool, course.id).await?;
                destroy_subscriptions = facts.has_active_child_subscriptions;
                active = false;
                state_changed = true;
            }
        }
    }
    let stored = existing.as_ref().map(|t| parse_restrictions(t.default_restrictions.as_deref()));
    let stored_by_type = existing
        .as_ref()
        .map(|t| parse_stored_by_type(t.default_restrictions_by_type.as_deref()))
        .unwrap_or_default();
    // `set_defaults`: a new template restricts content
    let mut restrictions = stored.clone().filter(|r| !r.is_empty()).unwrap_or_else(|| vec![("content".into(), true)]);
    let mut use_by_type = existing.as_ref().is_some_and(|t| t.use_default_restrictions_by_type);
    let mut by_type: Option<Vec<(String, Restrictions)>> = None;
    let mut restrictions_changed = false;
    let mut invalid_restrictions = false;
    let mut sync_default_restrictions = false;
    if active && keys.iter().any(|k| cm.contains_key(*k)) {
        if cm.contains_key("use_blueprint_restrictions_by_object_type") {
            let v = param_to_bool(cm.get("use_blueprint_restrictions_by_object_type"))?;
            restrictions_changed |= v != use_by_type;
            use_by_type = v;
        }
        if let Some(p) = cm.get("blueprint_restrictions") {
            match restrictions_param(p) {
                Ok(r) => {
                    restrictions_changed |= !same_restrictions(&r, stored.as_ref().unwrap_or(&vec![]));
                    restrictions = r;
                }
                Err(()) => {
                    restrictions_changed = true;
                    invalid_restrictions = true;
                }
            }
        }
        if let Some(p) = cm.get("blueprint_restrictions_by_object_type") {
            match p {
                Param::Hash(h) => {
                    let mut parsed = Vec::new();
                    for (t, r) in h {
                        let class_name = match t.as_str() {
                            "quiz" => "Quizzes::Quiz".to_string(),
                            "assignment" => "Assignment".to_string(),
                            "attachment" => "Attachment".to_string(),
                            "discussion_topic" => "DiscussionTopic".to_string(),
                            "wiki_page" => "WikiPage".to_string(),
                            "course_pace" => "CoursePace".to_string(),
                            _ => {
                                invalid_restrictions = true;
                                break;
                            }
                        };
                        debug_assert!(BLUEPRINT_OBJECT_TYPES.contains(&class_name.as_str()));
                        match restrictions_param(r) {
                            Ok(rr) => parsed.push((class_name, rr)),
                            Err(()) => {
                                invalid_restrictions = true;
                                break;
                            }
                        }
                    }
                    if invalid_restrictions {
                        restrictions_changed = true;
                    } else {
                        restrictions_changed |= !same_by_type(&parsed, &stored_by_type);
                        by_type = Some(parsed);
                    }
                }
                _ => {
                    restrictions_changed = true;
                    invalid_restrictions = true;
                }
            }
        }
        if restrictions_changed {
            let ok = match can_master {
                Some(v) => v,
                None => can_manage_master_courses(perm, account, me).await?,
            };
            if !ok {
                return Ok(BlueprintPlanResult::Unauthorized);
            }
            if invalid_restrictions {
                errors.push(("master_course_restrictions", "Invalid restrictions".to_string()));
                restrictions_changed = false;
            } else if existing.is_some()
                && cdb::blueprint_facts(pool, course.id).await?.has_default_restriction_tags
            {
                sync_default_restrictions = true;
            }
        }
    }
    let plan = if !state_changed && !restrictions_changed {
        None
    } else {
        Some(BlueprintPlan {
            existing,
            active,
            restrictions,
            use_by_type,
            by_type,
            restrictions_changed,
            destroy_subscriptions,
            sync_default_restrictions,
        })
    };
    Ok(BlueprintPlanResult::Ok { plan, errors })
}

async fn can_manage_master_courses(perm: &mut Perm<'_>, account: i64, me: i64) -> Result<bool, Fallback> {
    perm.ask(|p| p.grants(&p.facts.accounts[&AccountId(account)], Some(UserId(me)), "manage_master_courses"))
        .await
}

async fn apply_blueprint(
    conn: &mut canvas_db::PgConnection,
    course: &cdb::CourseFull,
    bp: &BlueprintPlan,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut restrictions = yaml::encode(&restrictions_yaml(&bp.restrictions));
    if let (Some(t), false) = (&bp.existing, bp.restrictions_changed) {
        restrictions = t.default_restrictions.clone().unwrap_or_default();
    }
    let by_type = match &bp.by_type {
        Some(t) => Some(yaml::encode(&YamlVal::Hash(
            t.iter().map(|(k, r)| (YamlVal::Str(k.clone()), restrictions_yaml(r))).collect(),
        ))),
        None => bp.existing.as_ref().and_then(|t| t.default_restrictions_by_type.clone()),
    };
    match &bp.existing {
        None => {
            cdb::insert_blueprint_template(
                conn,
                course.id,
                course.root_account_id,
                &restrictions,
                bp.use_by_type,
                by_type.as_deref(),
                now,
            )
            .await?
        }
        Some(t) => {
            cdb::update_blueprint_template(
                conn,
                t.id,
                if bp.active { "active" } else { "deleted" },
                (!restrictions.is_empty() || bp.restrictions_changed).then_some(restrictions.as_str()),
                bp.use_by_type,
                by_type.as_deref(),
                now,
            )
            .await?
        }
    }
    Ok(())
}

/// `Course#update_enrollment_states_if_necessary` (inline in tests):
/// `EnrollmentState.invalidate_states_for_course_or_section(course)`.
pub(super) async fn recalculate_course_enrollment_states(
    pool: &canvas_db::PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    recalculate_course_enrollment_states_of(pool, course_id, None, now).await
}

/// `EnrollmentState.invalidate_states` then `process_states_for` on a
/// course's enrollments of one type (or all), as a term date change does.
pub(crate) async fn recalculate_course_enrollment_states_of(
    pool: &canvas_db::PgPool,
    course_id: i64,
    kind: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    recalc_course_states(pool, course_id, Invalidate::States(kind), now).await
}

/// `EnrollmentState.invalidate_access_for_course(course, changed_keys)`:
/// a course's `restrict_student_future_view`/`past_view` changed.
async fn recalculate_course_access(
    pool: &canvas_db::PgPool,
    course_id: i64,
    changed_keys: &[&str],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut states: Vec<&str> = Vec::new();
    if changed_keys.contains(&"restrict_student_future_view") {
        states.extend(["pending_invited", "pending_active"]);
    }
    if changed_keys.contains(&"restrict_student_past_view") {
        states.push("completed");
    }
    recalc_course_states(pool, course_id, Invalidate::Access(&states), now).await
}

enum Invalidate<'a> {
    /// `invalidate_states` on one enrollment type, or all
    States(Option<&'a str>),
    /// `invalidate_access` on student and observer enrollments in these states
    Access(&'a [&'a str]),
}

async fn recalc_course_states(
    pool: &canvas_db::PgPool,
    course_id: i64,
    mode: Invalidate<'_>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::enrollments_store as es;
    let course = es::course_by_id(pool, course_id)
        .await?
        .ok_or_else(|| Fallback::after_write("course update recalc course missing"))?;
    // `Course#restrict_student_future_view?`: inherited from the account chain
    let cs = Settings::parse(course.settings.as_deref());
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let restrict_future = super::course_inherited_bool(&cs, &chain, "restrict_student_future_view", false)?;
    let restrict_past = super::course_inherited_bool(&cs, &chain, "restrict_student_past_view", false)?;
    let term = es::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = es::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let (invalidated, kind) = match mode {
        Invalidate::States(kind) => (cdb::invalidate_course_enrollment_states_of(&mut tx, course_id, kind).await?, kind),
        Invalidate::Access(states) => (cdb::invalidate_course_enrollment_access(&mut tx, course_id, states).await?, None),
    };
    if invalidated == 0 {
        tx.commit().await.map_err(Fallback::after_write)?;
        return Ok(());
    }
    let mut rows = cdb::course_enrollments_needing_state_calc_of(&mut tx, course_id, kind).await?;
    if matches!(mode, Invalidate::Access(_)) {
        rows.retain(|e| matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment"));
    }
    let mut sections: std::collections::HashMap<i64, es::SectionRow> = std::collections::HashMap::new();
    let mut touch: Vec<i64> = Vec::new();
    let mut expired = Vec::new();
    for e in &rows {
        if !sections.contains_key(&e.course_section_id) {
            let sec = es::section_by_id(pool, e.course_section_id)
                .await?
                .ok_or_else(|| Fallback::after_write("course update recalc section missing"))?;
            sections.insert(e.course_section_id, sec);
        }
        let sec = &sections[&e.course_section_id];
        let mut state = e.state.clone().unwrap_or_default();
        // a current state keeps its dates; only the access is recalculated
        let (mut started, mut until) = (e.state_started_at, e.state_valid_until);
        let mut access_current = e.access_is_current;
        let mut restricted = e.restricted_access;
        let mut changed = false;
        let mut expiring = None;
        if !e.state_is_current {
            let (mut st, s0, s1) = crate::routes::enrollments::compute_enrollment_state(
                &e.workflow_state,
                &e.kind,
                e.start_at,
                e.end_at,
                &course,
                sec,
                term.as_ref(),
                &overrides,
                now,
            );
            // a temporary enrollment past its end: its pairing's
            // `ending_enrollment_state` concludes, deactivates or destroys it
            if e.temporary_enrollment_source_user_id.is_some()
                && st == "completed"
                && course.workflow_state != "completed"
                && matches!(e.workflow_state.as_str(), "invited" | "active")
            {
                let (event, to) = crate::routes::enrollments::current_state::temporary_ending(pool, &course, e.id).await?;
                st = to.to_string();
                expiring = Some(event);
            }
            changed = st != state;
            (state, started, until) = (st, s0, s1);
        }
        let restrictable = matches!(e.kind.as_str(), "StudentEnrollment" | "ObserverEnrollment");
        if changed && restrictable {
            access_current = false;
        }
        if changed {
            touch.push(e.user_id);
        }
        if !access_current {
            restricted = if !restrictable {
                false
            } else if matches!(state.as_str(), "pending_invited" | "pending_active") {
                restrict_future
            } else if state == "completed" {
                restrict_past
            } else {
                false
            };
            access_current = true;
        }
        if let Some(event) = expiring {
            // the ending saves the enrollment first; the state saves after it
            expired.push((e.id, event, state, started, until, restricted, access_current));
            continue;
        }
        cdb::save_recalculated_enrollment_state(&mut tx, e.id, &state, started, until, restricted, access_current, now)
            .await?;
    }
    if !touch.is_empty() {
        touch.sort_unstable();
        touch.dedup();
        cdb::touch_users(&mut tx, &touch, now).await?;
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    for (id, event, state, started, until, restricted, access_current) in expired {
        let er = es::enrollment_in_course(pool, course.id, id)
            .await?
            .ok_or_else(|| Fallback::after_write("course update recalc enrollment missing"))?;
        // no request zone here: a final grader's version is written in UTC
        crate::routes::enrollments::callbacks::transition(
            pool, &course, &er, event, &crate::routes::calendar::tz::CalTz::utc(), now,
        )
        .await
        .map_err(Fallback::after_write)?;
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        cdb::save_recalculated_enrollment_state(&mut conn, id, &state, started, until, restricted, access_current, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}


async fn render_course_update_success(
    call: &Call,
    course_id: i64,
    me: i64,
    api_req: bool,
    headers_opt: Option<&HeaderMap>,
    accept_json: bool,
) -> Outcome {
    if !api_req && !accept_json {
        return render_web_update_redirect(
            call,
            course_id,
            headers_opt,
            "notice",
            "Course was successfully updated.",
            true,
        );
    }
    if !api_req {
        return render_web_course_json(call, course_id).await;
    }
    render_updated_course_json(call, course_id, me).await
}

/// `@course.as_json(methods: %i[readable_license quota account_name term_name
/// grading_standard_title storage_quota_mb])` (with the `course` root).
async fn render_web_course_json(call: &Call, course_id: i64) -> Outcome {
    // a raise below, after the update's write, is answered with the
    // normal exception page
    crate::after_write::note_committed_page(&call.ctx);
    let pool = call.ctx.app.db.default_pool();
    let mut r = cdb::course_as_json_row(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let ts = |t: Option<NaiveDateTime>| t.map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let yaml_json = |raw: Option<&str>, empty: Value| -> Result<Value, Fallback> {
        match raw.filter(|x| !x.trim().is_empty()) {
            None => Ok(empty),
            Some(raw) => {
                let y = crate::api::raised::yaml(raw)?;
                Ok(match yaml_to_json(Some(&y)) {
                    Value::Null => empty,
                    v => v,
                })
            }
        }
    };
    // `Course#tab_configuration`: the k6 default when unset and the theme is
    // on, else `super&.compact&.map(&:with_indifferent_access) || []`
    let tabs = if r.tab_configuration.as_deref().is_none_or(|x| x.trim().is_empty())
        && flag_enabled(call, ContextRef::Course(course_id), "canvas_k6_theme").await?
    {
        canvas_k6_tabs_json(call, course_id).await?
    } else {
        match yaml_json(r.tab_configuration.as_deref(), json!([]))? {
            Value::Array(a) => {
                let a: Vec<Value> = a.into_iter().filter(|v| !v.is_null()).collect();
                if let Some(bad) = a.iter().find(|v| !v.is_object()) {
                    return Err(no_method_for_json("with_indifferent_access", bad));
                }
                Value::Array(a)
            }
            // `Hash#compact.map` gives pairs
            Value::Object(o) if !o.values().all(Value::is_null) => {
                return Err(no_method_for_json("with_indifferent_access", &json!([])));
            }
            Value::Object(_) => json!([]),
            other => return Err(no_method_for_json("compact", &other)),
        }
    };
    let chain = cdb::account_chain(pool, r.account_id).await?;
    if r.self_enrollment_code.is_none() && r.self_enrollment == Some(true)
        && super::self_enroll::allowed(chain.iter().map(|a| a.settings.as_deref()), r.sis_source_id.is_some())
    {
        r.self_enrollment_code = super::self_enroll::generate_code(pool).await.map_err(Fallback::after_write)?;
    }
    // `Course#storage_quota`: the column, else the account chain's default
    let quota = r
        .storage_quota
        .or_else(|| chain.iter().find_map(|a| a.default_storage_quota))
        .unwrap_or(500_000_000);
    let license = r.license.as_deref().unwrap_or("private");
    let readable_license = super::settings_html::readable_license(license);
    let stuck: Vec<&str> = r
        .stuck_sis_fields
        .as_deref()
        .map_or(vec![], |s| s.split(',').filter(|f| !f.is_empty()).collect());
    let fields: Vec<(&str, Value)> = vec![
        ("id", json!(r.id)),
        ("name", json!(r.name)),
        ("account_id", json!(r.account_id)),
        ("group_weighting_scheme", json!(r.group_weighting_scheme)),
        ("workflow_state", json!(r.workflow_state)),
        ("start_at", json!(ts(r.start_at))),
        ("conclude_at", json!(ts(r.conclude_at))),
        ("grading_standard_id", json!(r.grading_standard_id)),
        ("is_public", json!(r.is_public)),
        ("allow_student_wiki_edits", json!(r.allow_student_wiki_edits)),
        ("created_at", json!(ts(Some(r.created_at)))),
        ("updated_at", json!(ts(Some(r.updated_at)))),
        ("show_public_context_messages", json!(r.show_public_context_messages)),
        ("syllabus_body", json!(r.syllabus_body)),
        // `add_setting :allow_student_forum_attachments, boolean: true, default: true`
        // shadows the column
        (
            "allow_student_forum_attachments",
            json!(Settings::parse(r.settings.as_deref()).get("allow_student_forum_attachments").and_then(|v| v.as_bool()).unwrap_or(true)),
        ),
        ("default_wiki_editing_roles", json!(r.default_wiki_editing_roles)),
        ("wiki_id", json!(r.wiki_id)),
        ("allow_student_organized_groups", json!(r.allow_student_organized_groups)),
        ("course_code", json!(r.course_code)),
        ("default_view", json!(r.default_view)),
        ("abstract_course_id", json!(r.abstract_course_id)),
        ("root_account_id", json!(r.root_account_id)),
        ("enrollment_term_id", json!(r.enrollment_term_id)),
        ("sis_source_id", json!(r.sis_source_id)),
        ("sis_batch_id", json!(r.sis_batch_id)),
        ("open_enrollment", json!(r.open_enrollment)),
        ("storage_quota", json!(quota)),
        ("tab_configuration", json!(tabs)),
        ("allow_wiki_comments", json!(r.allow_wiki_comments)),
        ("turnitin_comments", json!(r.turnitin_comments)),
        ("self_enrollment", json!(r.self_enrollment)),
        ("license", json!(r.license)),
        ("indexed", json!(r.indexed)),
        ("restrict_enrollments_to_course_dates", json!(r.restrict_enrollments_to_course_dates)),
        ("template_course_id", json!(r.template_course_id)),
        ("locale", json!(r.locale)),
        ("settings", json!(yaml_json(r.settings.as_deref(), json!({}))?)),
        ("replacement_course_id", json!(r.replacement_course_id)),
        ("stuck_sis_fields", json!(stuck)),
        ("public_description", json!(r.public_description)),
        ("self_enrollment_code", json!(r.self_enrollment_code)),
        ("self_enrollment_limit", json!(r.self_enrollment_limit)),
        ("integration_id", json!(r.integration_id)),
        // `TimeZone#as_json` is the tzinfo identifier; no course zone means the
        // root account's `default_time_zone` (falling back to UTC)
        (
            "time_zone",
            json!(match r
                .time_zone
                .as_deref()
                .filter(|z| !z.is_empty())
                .or_else(|| chain.last().and_then(|a| a.default_time_zone.as_deref()).filter(|z| !z.is_empty()))
            {
                None | Some("UTC" | "Etc/UTC") => "Etc/UTC".to_string(),
                Some(z) => crate::routes::calendar::tz::CalTz::resolve(Some(z))?.iana,
            }),
        ),
        ("lti_context_id", json!(r.lti_context_id)),
        ("turnitin_id", json!(r.turnitin_id)),
        ("show_announcements_on_home_page", json!(r.show_announcements_on_home_page)),
        ("home_page_announcement_limit", json!(r.home_page_announcement_limit)),
        ("latest_outcome_import_id", json!(r.latest_outcome_import_id)),
        ("grade_passback_setting", json!(r.grade_passback_setting)),
        ("template", json!(r.template)),
        ("homeroom_course", json!(r.homeroom_course)),
        ("sync_enrollments_from_homeroom", json!(r.sync_enrollments_from_homeroom)),
        ("homeroom_course_id", json!(r.homeroom_course_id)),
        ("deleted_at", json!(ts(r.deleted_at))),
        ("archived_at", json!(ts(r.archived_at))),
        ("horizon_course", json!(r.horizon_course)),
        ("content_library", json!(r.content_library)),
        ("career_learning_library_only", json!(r.career_learning_library_only)),
        ("readable_license", json!(readable_license)),
        ("quota", json!(quota)),
        ("account_name", json!(r.account_name)),
        ("term_name", json!(r.term_name)),
        ("grading_standard_title", {
            let gs_id = r
                .grading_standard_id
                .or_else(|| chain.iter().find_map(|a| a.grading_standard_id));
            match gs_id {
                None => Value::Null,
                Some(id) => match canvas_db::courses_settings_rows::grading_standard(pool, id).await? {
                    Some(gs) => json!(gs.title.unwrap_or_else(|| "Default Grading Scheme".into())),
                    None if r.grading_standard_id.is_some() => json!("Default Grading Scheme"),
                    None => Value::Null,
                },
            }
        }),
        ("storage_quota_mb", json!(quota / 1_000_000)),
    ];
    let course: Map<String, Value> = fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let body = json!({ "course": Value::Object(course) });
    Ok(call.json(body))
}

/// Ruby's `NoMethodError` for a method called on a decoded yaml value.
fn no_method_for_json(method: &str, v: &Value) -> Fallback {
    let receiver = match v {
        Value::Null => "nil".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::String(_) => "an instance of String".into(),
        Value::Number(n) if n.is_f64() => "an instance of Float".into(),
        Value::Number(_) => "an instance of Integer".into(),
        Value::Array(_) => "an instance of Array".into(),
        Value::Object(_) => "an instance of Hash".into(),
    };
    Fallback::raised("NoMethodError", format!("undefined method '{method}' for {receiver}"))
}

/// `Course#canvas_k6_tab_configuration`: `Course.default_tabs` (labels in
/// the request's locale), the k6 ones first and the rest `hidden: true`.
async fn canvas_k6_tabs_json(call: &Call, course_id: i64) -> Result<Value, Fallback> {
    use crate::page::nav::{TabId, *};
    let pool = call.ctx.app.db.default_pool();
    let content = canvas_db::nav_tabs::course_content(pool, course_id).await?;
    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
    let defaults = course_defaults(course_id, content.conference_tab_name());
    let routes: [(i64, &str, Option<&str>); 17] = [
        (TAB_HOME, "course_path", None),
        (TAB_ANNOUNCEMENTS, "course_announcements_path", Some("icon-announcement")),
        (TAB_ASSIGNMENTS, "course_assignments_path", Some("icon-assignment")),
        (TAB_DISCUSSIONS, "course_discussion_topics_path", Some("icon-discussion")),
        (TAB_GRADES, "course_grades_path", None),
        (TAB_PEOPLE, "course_users_path", None),
        (TAB_PAGES, "course_wiki_path", None),
        (TAB_FILES, "course_files_path", Some("icon-folder")),
        (TAB_SYLLABUS, "syllabus_course_assignments_path", None),
        (TAB_OUTCOMES, "course_outcomes_path", None),
        (TAB_RUBRICS, "course_rubrics_path", None),
        (TAB_QUIZZES, "course_quizzes_path", None),
        (TAB_MODULES, "course_context_modules_path", None),
        (TAB_CONFERENCES, "course_conferences_path", None),
        (TAB_COLLABORATIONS, "course_collaborations_path", None),
        (TAB_COLLABORATIONS_NEW, "course_lti_collaborations_path", None),
        (TAB_SETTINGS, "course_settings_path", None),
    ];
    let visible_ids = [TAB_HOME, TAB_ANNOUNCEMENTS, TAB_GRADES, TAB_MODULES];
    let mut visible = Vec::new();
    let mut hidden = Vec::new();
    for tab in &defaults {
        let TabId::Builtin(id) = tab.id else { continue };
        let Some((_, href, icon)) = routes.iter().find(|(i, ..)| *i == id) else { continue };
        let tab = tab.localized(&locale)?;
        let mut o = Map::new();
        o.insert("id".into(), json!(id));
        o.insert("label".into(), json!(tab.label));
        o.insert("css_class".into(), json!(tab.css_class));
        o.insert("href".into(), json!(href));
        if let Some(i) = icon {
            o.insert("icon".into(), json!(i));
        }
        if let Some(v) = &tab.visibility {
            o.insert("visibility".into(), json!(v));
        }
        if visible_ids.contains(&id) {
            visible.push(Value::Object(o));
        } else {
            o.insert("hidden".into(), json!(true));
            hidden.push(Value::Object(o));
        }
    }
    visible.extend(hidden);
    Ok(Value::Array(visible))
}

fn render_web_update_redirect(
    call: &Call,
    course_id: i64,
    headers_opt: Option<&HeaderMap>,
    flash_key: &'static str,
    flash_msg: &str,
    allow_continue_to: bool,
) -> Outcome {
    let empty_headers = HeaderMap::new();
    let headers = headers_opt.unwrap_or(&empty_headers);
    // `redirect_to(params[:continue_to].presence || course_url(@course))`:
    // Canvas leaves `raise_on_open_redirects` off, so any host goes
    let target = match call.params.get("continue_to").filter(|s| allow_continue_to && !s.trim().is_empty()) {
        Some(ct) => crate::redirect::location(&call.origin, ct),
        None => format!("{}/courses/{}", call.origin, course_id),
    };
    // `redirect_to`'s `ILLEGAL_HEADER_VALUE_REGEX`, after the save
    if target.bytes().any(|b| b < 0x20 && b != b'\t') {
        // the 500 page shows the flash set before `redirect_to` raised
        let mut page = crate::page::Page::default();
        page.flash_now.push((flash_key, flash_msg.to_owned()));
        crate::after_write::note_page(page);
        return Err(crate::after_write::page_exception(
            crate::after_write::RubyError {
                class: "ActionController::Redirecting::UnsafeRedirectError",
                message: format!("The redirect URL {target} contains one or more illegal HTTP header field character. Set of legal characters defined in https://datatracker.ietf.org/doc/html/rfc7230#section-3.2.6"),
            },
            ErrorAt { no_context: true, ..ErrorAt::default() },
        ));
    }
    let cookie_key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
        cookie_key,
        headers,
        now_ts,
    );
    let flash = crate::routes::auth::session_cookie::marshal_hash(vec![
        (
            "discard",
            crate::routes::auth::session_cookie::SessionVal::Array(Vec::new()),
        ),
        (
            "flashes",
            crate::routes::auth::session_cookie::marshal_hash(vec![(
                flash_key,
                crate::routes::auth::session_cookie::SessionVal::Str(
                    flash_msg.as_bytes().to_vec(),
                    canvas_core::marshal::Encoding::Utf8,
                ),
            )]),
        ),
    ]);
    sess.set("flash", flash);
    let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
    let mut res = crate::redirect::found(&target);
    if let Ok(loc) = axum::http::HeaderValue::from_bytes(target.as_bytes()) {
        // non-ASCII bytes go out as Rack writes them
        res = axum::response::IntoResponse::into_response((StatusCode::FOUND, ""));
        res.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/html; charset=utf-8"));
        res.headers_mut().insert(header::LOCATION, loc);
    }
    res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    Ok(res)
}

async fn render_updated_course_json(call: &Call, course_id: i64, me: i64) -> Outcome {
    render_course_json(call, course_id, me, &["hide_final_grades".to_string()]).await
}

/// `course_json(@course, @current_user, session, includes, nil)`.
pub(super) async fn render_course_json(call: &Call, course_id: i64, me: i64, includes: &[String]) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let need = Need {
        course: Some(course_id),
        course_json: vec![course_id],
        viewer: Some(me),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    crate::routes::courses::apply_test_mode_default_tz(call, &mut rows);
    let mut perm = Perm::load(
        call,
        &rows.policy_scope(Some(me), call.ctx.domain_root_account.id),
    )
    .await?;
    let body = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            v.course_json(&CourseArgs {
                course: course_id,
                includes,
                enrollments: None,
                prefer_friendly_name: true,
            })
        })
        .await??;
    Ok(call.json(Value::Object(body)))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/courses` (`courses#create`)
// ============================================================================

async fn api_create_action(call: Call, raw_account: String, lang: Option<String>, web: Option<WebDestroy>) -> Outcome {
    let source = if web.is_some() { "manual" } else { "api" };
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = crate::api::find::account_id(&call.ctx, &raw_account).await?.map(GlobalId) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, gid.0).await?;
    let Some(acct) = chain.first() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if acct.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let site_admin = crate::site_admin::id(&call.ctx).await?;

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(gid.0), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_create, can_manage_storage, can_manage_visibility, can_manage_sis) = perm
        .ask(|p| {
            let a = &p.facts.accounts[&AccountId(gid.0)];
            (
                p.grants(a, Some(UserId(me)), "create_courses"),
                p.grants(a, Some(UserId(me)), "manage_storage_quotas"),
                p.grants(a, Some(UserId(me)), "manage_course_visibility"),
                p.grants(a, Some(UserId(me)), "manage_sis"),
            )
        })
        .await?;
    // `api_request? && ...`
    let can_manage_sis = can_manage_sis && web.is_none();
    if !can_create {
        if flag_enabled(&call, ContextRef::Account(site_admin), "mcc_specific_error_message").await?
        {
            let dom_chain = cdb::account_chain(pool, call.ctx.domain_root_account.id).await?;
            let dom_settings = Settings::parse(dom_chain.last().and_then(|a| a.settings.as_deref()));
            if dom_settings.truthy("teachers_can_create_courses")
                && !dom_settings.truthy("teachers_can_create_courses_anywhere")
            {
                if cdb::teaches_in_account(pool, me, call.ctx.domain_root_account.id, gid.0).await? {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::UNAUTHORIZED,
                        json!({ "error": "manually_created_courses_subaccount_error" }),
                    )));
                }
            }
        }
        if let Some(w) = &web {
            return super::web_refuse_at(&call, w.accept_json, ErrorAt { no_context: true, js_env_from_view: true, ..ErrorAt::default() });
        }
        return Ok(unauthorized(&call));
    }

    let params = &call.params;
    // `create` loads `@account`, never `@context`
    crate::after_write::note_no_context();
    let empty_map: indexmap::IndexMap<String, Param> = indexmap::IndexMap::new();
    let cm = match params.value("course") {
        None => &empty_map,
        Some(Param::Hash(m)) => m,
        // `params[:course].permit(...)`
        Some(p) => return Err(Fallback::no_method_on("permit", p)),
    };
    let get_str = |k: &str| -> Option<String> {
        cm.get(k).and_then(|p| match p {
            Param::Str(s) => Some(s.clone()),
            Param::Num(s) => Some(s.clone()),
            Param::Bool(b) => Some(b.to_string()),
            Param::Null => Some(String::new()),
            _ => None,
        })
    };

    // `process_incoming_html_content` in the controller; `sanitize_field` in before_save
    let raw_syllabus = get_str("syllabus_body").filter(|s| !s.is_empty());
    // the permitted `belongs_to` writers take only a record (or nil)
    association_params(cm)?;

    // Sub-account (`course[account_id]`)
    let target_chain = if let Some(sub_raw) = get_str("account_id")
        && !matches!(cm.get("account_id"), Some(Param::Null | Param::Bool(false)))
        && crate::api::paginate::ruby_to_i(&sub_raw) != gid.0
    {
        let Some(sub_id) = crate::api::find::find_id(&sub_raw)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let sc = cdb::account_chain(pool, sub_id).await?;
        if !sc.iter().any(|a| a.id == gid.0) {
            return Ok(call.error(ApiError::NotFound));
        }
        sc
    } else {
        chain.clone()
    };
    let target_acct = target_chain.first().unwrap();
    let target_root = target_chain.last().unwrap();
    let target_account_id = target_acct.id;
    // simply_versioned saves a first version (schema order: a new record
    // touched nothing first)
    let create_version = raw_syllabus.is_some()
        && crate::routes::courses::settings::flag_enabled(&call, ContextRef::Account(target_account_id), "syllabus_versioning").await?;
    // (processed for the audit, sanitized for the row)
    let new_syllabus: Option<(String, String)> = match &raw_syllabus {
        Some(sb) => {
            let processed = crate::user_content::process_incoming(&crate::user_content::Req::from(&call), sb).await?;
            let html = crate::user_content::sanitize(&processed)?;
            Some((processed, html))
        }
        None => None,
    };
    let target_root_id = target_root.id;
    let chain_ids: Vec<i64> = target_chain.iter().map(|a| a.id).collect();

    // Load policy for target_account_id if different from gid.0 (for inherited_setting)
    let target_scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![
            AccountId(target_account_id),
            AccountId(target_root_id),
            AccountId(call.ctx.domain_root_account.id),
        ],
        ..Default::default()
    };
    let mut target_perm = Perm::load(&call, &target_scope).await?;
    let (elementary_enabled, rqd_acct_val, rqd_acct_locked) = target_perm
        .ask(|p| {
            let el = p
                .inherited_setting(AccountId(target_account_id), "enable_as_k5_account", false)
                .0;
            let (rqd_v, rqd_l) =
                p.inherited_setting(AccountId(target_account_id), "restrict_quantitative_data", false);
            (el, rqd_v, rqd_l)
        })
        .await?;

    // Resolve enrollment_term_id (`term_id` takes precedence over `enrollment_term_id`)
    let raw_term = get_str("term_id")
        .filter(|s| !s.is_empty())
        .or_else(|| get_str("enrollment_term_id").filter(|s| !s.is_empty()));
    let explicit_term_id = if let Some(ts) = raw_term {
        // `api_find(@account.root_account.enrollment_terms, term_id)`
        let Some(term_id) = crate::api::find::enrollment_term_id(&call.ctx, target_root_id, &ts, true).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !cdb::enrollment_term_exists_in_root(pool, target_root_id, term_id).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        Some(term_id)
    } else {
        None
    };

    let sis_course_id = if can_manage_sis {
        cm.get("sis_course_id").and_then(|p| match p {
            Param::Null => None,
            Param::Str(s) => Some(s.clone()),
            Param::Num(s) => Some(s.clone()),
            Param::Bool(b) => Some(b.to_string()),
            _ => None,
        })
    } else {
        None
    };

    let apply_weights_present = cm.get("apply_assignment_group_weights").is_some_and(|p| {
        !matches!(p, Param::Null | Param::Bool(false))
    });
    let apply_weights_bool = if apply_weights_present {
        Some(param_to_bool(cm.get("apply_assignment_group_weights"))?)
    } else {
        None
    };

    let post_manually_opt = if cm.contains_key("post_manually") {
        Some(param_to_bool(cm.get("post_manually"))?)
    } else {
        None
    };

    let has_end_at = get_str("end_at").is_some_and(|s| !s.trim().is_empty());
    let course_end_include = if has_end_at { "end_at" } else { "conclude_at" };

    let enable_sis_reactivation = can_manage_sis
        && params.has("enable_sis_reactivation")
        && param_to_bool(params.value("enable_sis_reactivation"))?;
    let skip_course_template =
        params.has("skip_course_template") && param_to_bool(params.value("skip_course_template"))?;
    let enroll_me = params.get("enroll_me") == Some("true");
    let do_offer = web.is_none() && params.has("offer") && param_to_bool(params.value("offer"))?;

    let mut errors: Map<String, Value> = Map::new();
    let add_err = |errors: &mut Map<String, Value>, attr: &str, msg: &str| {
        let entry = json!({ "attribute": attr, "message": msg, "type": msg });
        match errors.get_mut(attr) {
            Some(Value::Array(arr)) => arr.push(entry),
            _ => {
                errors.insert(attr.to_string(), Value::Array(vec![entry]));
            }
        }
    };

    if target_root_id == site_admin {
        add_err(
            &mut errors,
            "root_account_id",
            "Courses cannot be created on the site_admin account.",
        );
    }

    let now = call.ctx.clock.now_naive();

    // Check SIS reactivation path: finds deleted course in domain_root_account by sis_source_id.
    let reactivated = if enable_sis_reactivation {
        if let Some(ref sis) = sis_course_id {
            if !sis.is_empty() {
                cdb::find_deleted_course_by_sis(pool, call.ctx.domain_root_account.id, sis).await?
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let mut audit_changes: Map<String, Value> = Map::new();
    let course_id: i64;
    let course_name_for_section: String;
    let mut course_wf_state: String;
    let effective_homeroom_course: bool;
    let effective_sync_homeroom: bool;
    let effective_homeroom_id: Option<i64>;
    let mut effective_horizon_course = false;
    let mut effective_sis_batch_id: Option<i64> = None;
    let mut created_new_course = false;

    if let Some(existing) = reactivated {
        // Reactivation updates only workflow_state='claimed', account_id (if sub_account),
        // sis_source_id, apply_assignment_group_weights, grade_passback_setting — matching Rails.
        let mut new_account_id = existing.account_id;
        let mut new_root_account_id = existing.root_account_id;
        if target_account_id != gid.0 {
            new_account_id = target_account_id;
            new_root_account_id = target_root_id;
        }
        let mut new_gws = existing.group_weighting_scheme.clone();
        if let Some(aw) = apply_weights_bool {
            new_gws = if aw { Some("percent".into()) } else { None };
        }
        let mut new_gps = existing.grade_passback_setting.clone();
        if cm.contains_key("grade_passback_setting") {
            let gps = get_str("grade_passback_setting").unwrap_or_default();
            if !gps.is_empty() && gps != "nightly_sync" && gps != "disabled" {
                add_err(&mut errors, "grade_passback_setting", "Invalid grade_passback_setting");
            }
            new_gps = if gps.is_empty() { None } else { Some(gps) };
        }
        if !errors.is_empty() {
            return create_failed(&call, web.as_ref(), json!({ "errors": errors }));
        }
        audit_changes.insert("workflow_state".into(), json!([existing.workflow_state, "claimed"]));
        if new_account_id != existing.account_id {
            audit_changes.insert("account_id".into(), json!([existing.account_id, new_account_id]));
        }

        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        let mut fields = CourseUpdateFields {
            name: existing.name.clone(),
            course_code: existing.course_code.clone(),
            account_id: new_account_id,
            root_account_id: new_root_account_id,
            enrollment_term_id: existing.enrollment_term_id,
            workflow_state: "claimed".into(),
            grading_standard_id: existing.grading_standard_id,
            grade_passback_setting: new_gps,
            allow_student_forum_attachments: existing.allow_student_forum_attachments,
            allow_student_organized_groups: existing.allow_student_organized_groups,
            allow_student_wiki_edits: existing.allow_student_wiki_edits,
            allow_wiki_comments: existing.allow_wiki_comments,
            show_announcements_on_home_page: existing.show_announcements_on_home_page,
            home_page_announcement_limit: existing.home_page_announcement_limit,
            homeroom_course: existing.homeroom_course,
            sync_enrollments_from_homeroom: existing.sync_enrollments_from_homeroom,
            homeroom_course_id: existing.homeroom_course_id,
            horizon_course: existing.horizon_course,
            career_learning_library_only: existing.career_learning_library_only,
            template: existing.template,
            is_public: existing.is_public,
            open_enrollment: existing.open_enrollment,
            self_enrollment: existing.self_enrollment,
            self_enrollment_code: existing.self_enrollment_code.clone(),
            restrict_enrollments_to_course_dates: existing.restrict_enrollments_to_course_dates,
            start_at: existing.start_at,
            conclude_at: existing.conclude_at,
            default_view: existing.default_view.clone(),
            syllabus_body: existing.syllabus_body.clone(),
            public_description: existing.public_description.clone(),
            turnitin_comments: existing.turnitin_comments.clone(),
            license: existing.license.clone(),
            locale: existing.locale.clone(),
            time_zone: existing.time_zone.clone(),
            storage_quota: existing.storage_quota,
            group_weighting_scheme: new_gws,
            sis_source_id: sis_course_id.clone(),
            integration_id: existing.integration_id.clone(),
            indexed: existing.indexed,
            default_wiki_editing_roles: existing.default_wiki_editing_roles.clone(),
            show_public_context_messages: existing.show_public_context_messages,
            settings_yaml: existing.settings.clone().unwrap_or_default(),
            updated_at: now,
        };
        if fields.settings_yaml.is_empty() {
            fields.settings_yaml = yaml::encode(&YamlVal::Hash(vec![]));
        }
        cdb::update_course_full(&mut tx, existing.id, &fields)
            .await
            .map_err(Fallback::after_write)?;
        if new_account_id != existing.account_id {
            cdb::insert_course_account_associations(
                &mut tx,
                existing.id,
                None,
                new_root_account_id,
                &chain_ids,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        cdb::ensure_default_assignment_group(&mut tx, existing.id, new_root_account_id, now)
            .await
            .map_err(Fallback::after_write)?;
        if let Some(pm) = post_manually_opt {
            cdb::upsert_course_post_policy_with_root(&mut tx, existing.id, new_root_account_id, pm, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        remove_empty_changes(&mut audit_changes);
        if !audit_changes.is_empty() {
            // ActiveSupport JSON escapes HTML entities
        let audit_data = Value::Object(audit_changes)
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");
            let audit_uuid = random_uuid();
            let req_id = random_uuid();
            let inserted = cdb::insert_course_audit_record(
                &mut tx,
                &CourseAuditRecord {
                    uuid: &audit_uuid,
                    account_id: new_account_id,
                    course_id: existing.id,
                    data_json: &audit_data,
                    event_source: source,
                    event_type: "created",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(Fallback::after_write)?;
            if !inserted {
                let _ = tx.rollback().await;
                return Err(Fallback::AFTER_WRITE);
            }
        }
        tx.commit().await.map_err(crate::api::Fallback::after_write)?;
        course_id = existing.id;
        course_name_for_section = existing.name.unwrap_or_default();
        course_wf_state = "claimed".into();
        effective_homeroom_course = existing.homeroom_course;
        effective_sync_homeroom = existing.sync_enrollments_from_homeroom;
        effective_homeroom_id = existing.homeroom_course_id;
        effective_sis_batch_id = existing.sis_batch_id;
    } else {
        // write-safety-reset: the reactivation writes are in the other branch
        // Brand-new course build + validate + callbacks
        let raw_name = get_str("name").unwrap_or_default();
        let name = if raw_name.trim().is_empty() {
            "Unnamed Course".to_string()
        } else {
            raw_name.replace('\r', "")
        };
        // the length validations run after the `validate` methods
        let mut too_long: Vec<&'static str> = Vec::new();
        if name.chars().count() > 255 {
            too_long.push("name");
        }
        // `changed_settings(@course.changes)` runs before the save, so a
        // course code the save derives isn't in the audit record
        let course_code_given = get_str("course_code").is_some_and(|c| !c.is_empty());
        let course_code = match get_str("course_code") {
            Some(c) if !c.is_empty() => Some(c),
            _ => Some(derive_course_code(&name)),
        };

        let default_view = match get_str("default_view").filter(|s| !s.is_empty()) {
            Some(dv) => {
                if !VALID_DEFAULT_VIEWS.contains(&dv.as_str()) {
                    add_err(&mut errors, "default_view", "Home page is not valid");
                } else if dv == "wiki" {
                    add_err(&mut errors, "default_view", "A Front Page is required");
                }
                Some(dv)
            }
            None => Some("modules".to_string()),
        };

        let license = match cm.get("license") {
            None | Some(Param::Null) => None,
            Some(_) => {
                let l = get_str("license").unwrap_or_default();
                if cdb::VALID_LICENSES.contains(&l.as_str()) {
                    Some(l)
                } else {
                    Some("private".to_string())
                }
            }
        };

        let grade_passback_setting = if cm.contains_key("grade_passback_setting") {
            let gps = get_str("grade_passback_setting").unwrap_or_default();
            if !gps.is_empty() && gps != "nightly_sync" && gps != "disabled" {
                add_err(&mut errors, "grade_passback_setting", "Invalid grade_passback_setting");
            }
            if gps.is_empty() { None } else { Some(gps) }
        } else {
            None
        };

        // SIS ID & integration ID uniqueness
        if let Some(ref sis) = sis_course_id {
            if sis.is_empty() {
                errors.insert(
                    "sis_source_id".into(),
                    json!([{ "attribute": "sis_source_id", "message": "is too short (minimum is 1 character)", "type": "too_short" }]),
                );
            }
            if sis.chars().count() > 255 {
                too_long.push("sis_source_id");
            }
            if cdb::sis_course_id_exists_any_state(pool, target_root_id, sis, 0).await? {
                add_err(
                    &mut errors,
                    "sis_source_id",
                    &format!("SIS ID \"{sis}\" is already in use"),
                );
            }
        }
        let integration_id = get_str("integration_id").filter(|s| !s.is_empty());
        if let Some(ref iid) = integration_id {
            if cdb::integration_id_exists_any_state(pool, target_root_id, iid, 0).await? {
                add_err(
                    &mut errors,
                    "integration_id",
                    &format!("Integration ID \"{iid}\" is already in use"),
                );
            }
        }

        // Dates & restrict_enrollments_to_course_dates
        let restrict_dates = if cm.contains_key("restrict_enrollments_to_course_dates") {
            Some(param_to_bool(cm.get("restrict_enrollments_to_course_dates"))?)
        } else {
            None
        };
        let (start_at, conclude_at) = if restrict_dates == Some(true) {
            let s = parse_course_timestamp(&call, cm.get("start_at")).await?;
            let e = if has_end_at {
                parse_course_timestamp(&call, cm.get("end_at")).await?
            } else {
                parse_course_timestamp(&call, cm.get("conclude_at")).await?
            };
            if let (Some(sv), Some(ev)) = (s, e) {
                if ev < sv {
                    add_err(&mut errors, "conclude_at", "End date cannot be before start date");
                }
            }
            (s, e)
        } else {
            (None, None)
        };

        let mut yaml_entries: Vec<(YamlVal, YamlVal)> = Vec::new();
        let mut set_yaml = |key: &str, val| set_course_setting(&mut yaml_entries, key, val);

        // `apply_assignment_group_weights` / `group_weighting_scheme`
        let mut group_weighting_scheme =
            get_str("group_weighting_scheme").filter(|s| !s.is_empty());
        if let Some(aw) = apply_weights_bool {
            group_weighting_scheme = if aw { Some("percent".into()) } else { None };
        }
        if group_weighting_scheme.as_deref() == Some("percent") {
            set_yaml("show_total_grade_as_points", Some(YamlVal::Bool(false)));
        }

        // `course_format` (invalid values cleared in `assert_defaults`)
        if let Some(cf) = get_str("course_format").filter(|s| !s.is_empty()) {
            if matches!(cf.as_str(), "on_campus" | "online" | "blended") {
                set_yaml("course_format", Some(YamlVal::Str(cf)));
            }
        }

        // `course_color`
        if let Some(color) = get_str("course_color") {
            if !color.trim().is_empty() && color.len() > 1 {
                if let Some(norm) = normalize_hex_color(&color) {
                    set_yaml("course_color", Some(YamlVal::Str(norm)));
                } else {
                    add_err(&mut errors, "course_color", "Invalid hexcode provided");
                }
            }
        }

        // `default_due_time`
        if let Some(raw_dt) = get_str("default_due_time").filter(|s| !s.is_empty()) {
            let norm = normalize_due_time(&call, &raw_dt).await?;
            set_yaml("default_due_time", norm.map(YamlVal::Str));
        }

        // `friendly_name` -> `alt_name`
        if let Some(fn_s) = get_str("friendly_name").filter(|s| !s.is_empty()) {
            set_yaml("alt_name", Some(YamlVal::Str(fn_s)));
        }

        // `time_zone`
        let time_zone = get_str("time_zone").filter(|z| crate::time_parse::rails_zone_exists(z));
        let locale = get_str("locale").filter(|locale| !locale.is_empty());
        if locale.as_deref().is_some_and(|locale| !crate::api::locale::available(locale)) {
            errors.insert(
                "locale".into(),
                json!([{ "attribute": "locale", "message": "is not included in the list", "type": "inclusion" }]),
            );
        }

        // `storage_quota` / `storage_quota_mb` (only if `can_manage_storage`)
        let storage_quota = if can_manage_storage {
            // `storage_quota_mb=` is `val.to_i.decimal_megabytes`; both go through `storage_quota=`
            let raw = match (get_str("storage_quota_mb"), get_str("storage_quota")) {
                (Some(mb), _) => Some(crate::api::paginate::ruby_to_i(&mb) as f64 * 1_000_000.0),
                (None, Some(q)) => Some(ruby_to_f(&q)),
                (None, None) => None,
            };
            match raw {
                Some(val) => {
                    let account_default =
                        target_chain.iter().find_map(|a| a.default_storage_quota).unwrap_or(500_000_000);
                    storage_quota_value(val, account_default)?
                }
                None => None,
            }
        } else {
            None
        };

        // Visibility settings (stripped unless `can_manage_visibility`)
        let is_public = if !can_manage_visibility {
            Some(false)
        } else if cm.contains_key("is_public") {
            Some(param_to_bool(cm.get("is_public"))?)
        } else {
            None
        };
        if can_manage_visibility {
            for vis_key in ["public_syllabus", "is_public_to_auth_users", "public_syllabus_to_auth"]
            {
                if cm.contains_key(vis_key) {
                    let b = param_to_bool(cm.get(vis_key))?;
                    set_yaml(vis_key, Some(YamlVal::Bool(b)));
                }
            }
        }

        // Boolean YAML settings
        for &(param_name, yaml_key) in &[
            ("hide_final_grades", "hide_final_grade"),
            ("hide_distribution_graphs", "hide_distribution_graphs"),
            ("hide_sections_on_course_users_page", "hide_sections_on_course_users_page"),
            ("allow_student_forum_attachments", "allow_student_forum_attachments"),
            ("allow_student_discussion_topics", "allow_student_discussion_topics"),
            ("allow_student_discussion_editing", "allow_student_discussion_editing"),
            ("show_total_grade_as_points", "show_total_grade_as_points"),
            ("lock_all_announcements", "lock_all_announcements"),
            ("restrict_student_past_view", "restrict_student_past_view"),
            ("restrict_student_future_view", "restrict_student_future_view"),
            ("restrict_quantitative_data", "restrict_quantitative_data"),
            ("syllabus_course_summary", "syllabus_course_summary"),
            ("filter_speed_grader_by_student_group", "filter_speed_grader_by_student_group"),
            ("default_student_gradebook_view", "default_student_gradebook_view"),
            ("organize_epub_by_content_type", "organize_epub_by_content_type"),
            ("enable_offline_web_export", "enable_offline_web_export"),
            ("enable_course_paces", "enable_course_paces"),
            ("conditional_release", "conditional_release"),
        ] {
            if cm.contains_key(param_name) {
                let b = param_to_bool(cm.get(param_name))?;
                set_yaml(yaml_key, Some(YamlVal::Bool(b)));
            }
        }
        if let Some(afgo) = get_str("allow_final_grade_override").filter(|s| !s.is_empty()) {
            set_yaml("allow_final_grade_override", Some(YamlVal::Str(afgo)));
        }

        // `set_restrict_quantitative_data_when_needed`
        if flag_enabled(&call, ContextRef::Account(target_root_id), "restrict_quantitative_data")
            .await?
            && rqd_acct_val
            && rqd_acct_locked
        {
            set_yaml("restrict_quantitative_data", Some(YamlVal::Bool(true)));
        }

        // `grading_standard_id`
        let grading_standard_id = if let Some(raw_gs) = get_str("grading_standard_id").filter(|s| !s.is_empty()) {
            raw_gs.parse::<i64>().ok()
        } else {
            None
        };

        let allow_wiki_comments = if cm.contains_key("allow_wiki_comments") {
            Some(param_to_bool(cm.get("allow_wiki_comments"))?)
        } else {
            None
        };
        let open_enrollment = if cm.contains_key("open_enrollment") {
            Some(param_to_bool(cm.get("open_enrollment"))?)
        } else {
            None
        };
        let self_enrollment = if cm.contains_key("self_enrollment") {
            Some(param_to_bool(cm.get("self_enrollment"))?)
        } else {
            None
        };
        let allow_student_organized_groups = if cm.contains_key("allow_student_organized_groups") {
            Some(param_to_bool(cm.get("allow_student_organized_groups"))?)
        } else {
            Some(true)
        };
        let indexed = if cm.contains_key("indexed") {
            Some(param_to_bool(cm.get("indexed"))?)
        } else {
            None
        };
        let show_public_context_messages = if cm.contains_key("show_public_context_messages") {
            Some(param_to_bool(cm.get("show_public_context_messages"))?)
        } else {
            None
        };
        let show_announcements_on_home_page = if cm.contains_key("show_announcements_on_home_page")
        {
            Some(param_to_bool(cm.get("show_announcements_on_home_page"))?)
        } else {
            None
        };
        let home_page_announcement_limit = if let Some(raw_lim) =
            get_str("home_page_announcement_limit").filter(|s| !s.is_empty())
        {
            // the integer column casts with `String#to_i`; nothing checks the range
            Some(integer_column(crate::api::paginate::ruby_to_i(&raw_lim), "home_page_announcement_limit")?)
        } else {
            None
        };
        let default_wiki_editing_roles =
            get_str("default_wiki_editing_roles").filter(|s| !s.is_empty());
        let allow_student_wiki_edits = Some(
            default_wiki_editing_roles
                .as_deref()
                .unwrap_or("")
                .split(',')
                .any(|r| r == "students"),
        );
        let public_description = get_str("public_description");
        let turnitin_comments = get_str("turnitin_comments").filter(|_| !matches!(cm.get("turnitin_comments"), Some(Param::Null)));
        let template = if cm.contains_key("template") {
            param_to_bool(cm.get("template"))?
        } else {
            false
        };
        let homeroom_course = if cm.contains_key("homeroom_course") {
            param_to_bool(cm.get("homeroom_course"))?
        } else {
            false
        };
        let sync_enrollments_from_homeroom = if cm.contains_key("sync_enrollments_from_homeroom") {
            param_to_bool(cm.get("sync_enrollments_from_homeroom"))?
        } else {
            false
        };
        let homeroom_course_id = get_str("homeroom_course_id")
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<i64>().ok());

        // `set_horizon_course` and `set_career_learning_library_only`
        let target_acct_settings = Settings::parse(target_acct.settings.as_deref());
        let horizon_acct_val = match target_acct_settings.get("horizon_account") {
            Some(yaml_rust2::Yaml::Boolean(true)) => true,
            Some(yaml_rust2::Yaml::Hash(h)) => h.iter().any(|(k, v)| {
                matches!(k, yaml_rust2::Yaml::String(s) if s == "value" || s == ":value")
                    && matches!(v, yaml_rust2::Yaml::Boolean(true))
            }),
            _ => false,
        };
        let is_horizon_account = horizon_acct_val
            && flag_enabled(&call, ContextRef::Account(target_account_id), "horizon_course_setting")
                .await?;
        let horizon_course = is_horizon_account;
        let param_cll = if cm.contains_key("career_learning_library_only") {
            param_to_bool(cm.get("career_learning_library_only"))?
        } else {
            false
        };
        let career_learning_library_only = param_cll
            && is_horizon_account
            && flag_enabled(&call, ContextRef::Account(target_root_id), "horizon_learning_library_ms2")
                .await?;

        // `set_self_enrollment_code`
        let self_enrollment_code = if self_enrollment == Some(true)
            && super::self_enroll::allowed(target_chain.iter().map(|a| a.settings.as_deref()), sis_course_id.is_some())
        {
            super::self_enroll::generate_code(pool).await?
        } else {
            None
        };

        // `snapshot_account_default_discussion_settings`
        let template_id = target_chain
            .iter()
            .find_map(|a| a.course_template_id)
            .filter(|&id| id != 0);
        let template_course = if let Some(tid) = template_id {
            cdb::course_by_id(pool, tid)
                .await?
                .filter(|c| c.workflow_state != "deleted")
        } else {
            None
        };
        if let Some(ref tpl) = template_course {
            if flag_enabled(&call, ContextRef::Account(target_root_id), "default_discussion_options")
                .await?
            {
                if let Some(raw_yaml) = tpl.settings.as_deref().filter(|s| !s.is_empty()) {
                    if let Ok(YamlVal::Hash(entries))
                    | Ok(YamlVal::HashWithIndifferentAccess(entries)) = yaml::decode(raw_yaml)
                    {
                        if let Some(v) = get_yaml_val(&entries, "use_default_discussion_settings") {
                            set_yaml("use_default_discussion_settings", Some(v.clone()));
                        }
                        if let Some(v) = get_yaml_val(&entries, "default_discussion_settings") {
                            set_yaml("default_discussion_settings", Some(v.clone()));
                        }
                    }
                }
            }
        }

        if course_code.as_deref().is_some_and(|c| c.chars().count() > 255) {
            too_long.push("course_code");
        }
        too_long.sort_by_key(|a| ["name", "sis_source_id", "course_code"].iter().position(|x| x == a));
        for attr in too_long {
            push_too_long(&mut errors, attr);
        }
        if !errors.is_empty() {
            return create_failed(&call, web.as_ref(), json!({ "errors": errors }));
        }

        if new_syllabus.is_some() {
            // `update_syllabus_timestamp` (before_save, so not audited): `Time#to_s`
            let stamp = now.format("%Y-%m-%d %H:%M:%S UTC").to_string();
            yaml_entries.push((YamlVal::Symbol("syllabus_updated_at".into()), YamlVal::Str(stamp)));
        }
        let settings_yaml = if yaml_entries.is_empty() {
            None
        } else {
            Some(yaml::encode(&YamlVal::Hash(yaml_entries)))
        };
        let course_uuid = crate::file_store::generate_uuid();

        // The controller snapshots changes before Course fills in its
        // default name and code during save.
        if !raw_name.is_empty() {
            audit_changes.insert("name".into(), json!([Value::Null, raw_name]));
        }
        audit_changes.insert("account_id".into(), json!([Value::Null, target_account_id]));
        if let Some((processed, _)) = &new_syllabus {
            audit_changes.insert("syllabus_body".into(), json!([Value::Null, processed]));
        }
        if course_code_given {
            audit_changes.insert("course_code".into(), json!([Value::Null, course_code]));
        }
        if let Some(ref value) = locale {
            audit_changes.insert("locale".into(), json!([Value::Null, value]));
        }
        if let Some(ref value) = time_zone {
            audit_changes.insert("time_zone".into(), json!([Value::Null, value]));
        }
        if let Some(ref value) = turnitin_comments {
            audit_changes.insert("turnitin_comments".into(), json!([Value::Null, value]));
        }

        // `LinkedAttachmentHandler` on `syllabus_body`, planned before any write
        let syllabus_associations = match &new_syllabus {
            Some((_, html)) => {
                let owner = crate::user_content::Owner {
                    class: "Course",
                    id: None,
                    context: None,
                    root_account_id: Some(target_root_id),
                    concern: Some("syllabus_body"),
                };
                Some(crate::user_content::plan_associations(&crate::user_content::Req::from(&call), Some(html), &owner, Some(me)).await?)
            }
            None => None,
        };
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        let term_id = match explicit_term_id {
            Some(id) => id,
            None => cdb::find_or_create_default_enrollment_term(&mut tx, target_root_id, now)
                .await
                .map_err(Fallback::after_write)?,
        };
        let new_id = cdb::insert_course(
            &mut tx,
            &NewCourseRow {
                name: name.clone(),
                course_code,
                account_id: target_account_id,
                root_account_id: target_root_id,
                enrollment_term_id: term_id,
                workflow_state: "created".into(),
                uuid: course_uuid,
                grading_standard_id,
                grade_passback_setting,
                allow_student_forum_attachments: Some(false),
                allow_student_organized_groups,
                allow_student_wiki_edits,
                allow_wiki_comments,
                show_announcements_on_home_page,
                home_page_announcement_limit,
                homeroom_course,
                sync_enrollments_from_homeroom,
                homeroom_course_id,
                horizon_course,
                career_learning_library_only,
                template,
                is_public,
                open_enrollment,
                self_enrollment,
                self_enrollment_code,
                restrict_enrollments_to_course_dates: restrict_dates,
                start_at,
                conclude_at,
                default_view,
                syllabus_body: new_syllabus.as_ref().map(|(_, html)| html.clone()),
                public_description,
                turnitin_comments,
                license,
                locale,
                time_zone,
                storage_quota,
                group_weighting_scheme,
                sis_source_id: sis_course_id,
                integration_id,
                indexed,
                default_wiki_editing_roles,
                show_public_context_messages,
                settings_yaml,
                now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
        canvas_db::fuc_tail3_rows::set_new_course_stuck_fields(&mut tx, new_id)
            .await
            .map_err(Fallback::after_write)?;

        if create_version {
            save_syllabus_versions(&mut tx, new_id, None, me, &[], now).await?;
        }
        cdb::insert_course_account_associations(
            &mut tx,
            new_id,
            None,
            target_root_id,
            &chain_ids,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;

        cdb::upsert_course_post_policy_with_root(
            &mut tx,
            new_id,
            target_root_id,
            post_manually_opt.unwrap_or(false),
            now,
        )
        .await
        .map_err(Fallback::after_write)?;

        cdb::ensure_default_assignment_group(&mut tx, new_id, target_root_id, now)
            .await
            .map_err(Fallback::after_write)?;

        // ActiveSupport JSON escapes HTML entities
        let audit_data = Value::Object(audit_changes)
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let inserted = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: target_account_id,
                course_id: new_id,
                data_json: &audit_data,
                event_source: source,
                event_type: "created",
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback::AFTER_WRITE);
        }
        tx.commit().await.map_err(crate::api::Fallback::after_write)?;
        if let Some(a) = &syllabus_associations {
            a.apply(&crate::user_content::Req::from(&call), new_id).await?;
        }

        course_id = new_id;
        course_name_for_section = name;
        course_wf_state = "created".into();
        effective_homeroom_course = homeroom_course;
        effective_sync_homeroom = sync_enrollments_from_homeroom;
        effective_homeroom_id = homeroom_course_id;
        effective_horizon_course = horizon_course;
        created_new_course = true;

        // `after_create :copy_from_course_template`
        if !skip_course_template {
            if let Some(tpl) = template_course {
                queue_course_template_copy(&call, course_id, tpl.id, target_root_id, target_root.settings.as_deref()).await?;
            }
        }
    }

    // `after_save :handle_horizon_activation`
    if created_new_course && effective_horizon_course {
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        let root_gid = if default_shard == 0 {
            target_root_id
        } else {
            default_shard * canvas_core::id::IDS_PER_SHARD + target_root_id
        };
        let course_gid = if default_shard == 0 {
            course_id
        } else {
            default_shard * canvas_core::id::IDS_PER_SHARD + course_id
        };
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "Course",
            course_id,
            "ingest_horizon_content",
        ));
        let opts = RubyOptions {
            strand: Strand::N(
                "horizon_content_discovery".into(),
                Some(root_gid.to_string()),
            ),
            singleton: Some(format!("horizon_content_discovery:{course_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
        ruby_jobs::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `enroll_me == "true"`
    if enroll_me {
        let role_id = cdb::built_in_role_id(pool, "TeacherEnrollment", target_root_id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        let sec_id = cdb::find_or_create_default_section(
            &mut tx,
            course_id,
            target_root_id,
            &course_name_for_section,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        cdb::insert_course_account_associations(
            &mut tx,
            course_id,
            Some(sec_id),
            target_root_id,
            &chain_ids,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        let e_uuid = random_uuid();
        cdb::enroll_teacher_in_new_course(
            &mut tx,
            me,
            course_id,
            sec_id,
            target_root_id,
            role_id,
            &e_uuid,
            &chain_ids,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        if course_wf_state == "created" {
            cdb::set_course_workflow_state(&mut tx, course_id, "claimed", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            canvas_db::fuc_tail3_rows::bump_course_enrollment_state_locks(&mut tx, course_id)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            course_wf_state = "claimed".into();
        }
        cdb::touch_user(&mut tx, me, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    }

    // `offer` (`api_request? && value_to_boolean(params[:offer])`)
    if do_offer {
        let domain_chain = cdb::account_chain(pool, call.ctx.domain_root_account.id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let domain_root_settings =
            Settings::parse(domain_chain.last().and_then(|a| a.settings.as_deref()));
        if domain_root_settings.truthy("require_confirmed_email")
            && !cdb::user_has_active_email(pool, me).await?
        {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({
                    "status": "unverified",
                    "errors": [{
                        "message": "user not authorized to perform that action until verifying email"
                    }]
                }),
            )));
        }
        if matches!(course_wf_state.as_str(), "created" | "claimed") {
            let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
            cdb::set_course_workflow_state(&mut tx, course_id, "available", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let audit_uuid = random_uuid();
            let req_id = random_uuid();
            let inserted = cdb::insert_course_audit_record(
                &mut tx,
                &CourseAuditRecord {
                    uuid: &audit_uuid,
                    account_id: target_account_id,
                    course_id,
                    data_json: "{}",
                    event_source: "api",
                    event_type: "published",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
            if !inserted {
                let _ = tx.rollback().await;
                return Err(crate::api::Fallback::AFTER_WRITE);
            }
            tx.commit().await.map_err(crate::api::Fallback::after_write)?;
        }
    }

    // K5 homeroom sync (`sync_homeroom_enrollments` + `sync_homeroom_participation`)
    if elementary_enabled
        && effective_sync_homeroom
        && effective_sis_batch_id.is_none()
    {
        if let Some(hcid) = effective_homeroom_id {
            sync_homeroom(&call, course_id, hcid, effective_homeroom_course, me, now, None).await.map_err(Fallback::after_write)?;
        }
    }

    if let Some(w) = &web {
        if !w.accept_json {
            return Ok(w.finish(crate::redirect::found(&format!("{}/courses/{course_id}", call.origin))));
        }
        return Ok(w.finish(render_created_course_json(&call, course_id, me, course_end_include).await?));
    }
    render_created_course_json(&call, course_id, me, course_end_include).await
}

async fn sync_homeroom(
    call: &Call, course_id: i64, hcid: i64, effective_homeroom_course: bool, me: i64, now: NaiveDateTime,
    update: Option<&CourseUpdateFields>,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
    let prog = progress::create(
        &mut conn,
        "sync_homeroom_enrollments",
        "Course",
        course_id,
        Some(me),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    cdb::reset_progress_queued(&mut conn, prog.id, now).await?;
    let job = RubyJob::ProgressWork {
        progress_id: prog.id,
        method: PerformableMethod::on_record("Course", course_id, "sync_homeroom_enrollments")
            .arg(RubyValue::ActiveRecord { class: "Progress".into(), id: prog.id }),
    };
    let opts = ruby_jobs::progress_job_options(shard_id);
    let enqueued = ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    let job_id_str = enqueued.id().map(|id| id.to_string());
    cdb::set_progress_user_and_job(&mut conn, prog.id, me, job_id_str.as_deref(), now)
        .await
        .map_err(Fallback::after_write)?;

    if !effective_homeroom_course {
        if let Some(linked) = cdb::course_by_id(pool, hcid).await? {
            if linked.workflow_state != "deleted" && linked.homeroom_course {
                let linked_scope = GroupScope {
                    accounts: vec![AccountId(linked.account_id), AccountId(linked.root_account_id)],
                    ..Default::default()
                };
                let mut linked_perm = Perm::load(&call, &linked_scope).await?;
                let linked_el = linked_perm
                    .ask(|p| {
                        p.inherited_setting(
                            AccountId(linked.account_id),
                            "enable_as_k5_account",
                            false,
                        )
                        .0
                    })
                    .await?;
                if linked_el {
                    let (r, s, e, tid) =
                        if linked.restrict_enrollments_to_course_dates == Some(true) {
                            (true, linked.start_at, linked.conclude_at, linked.enrollment_term_id)
                        } else {
                            (false, None, None, linked.enrollment_term_id)
                        };
                    if let Some(fields) = update {
                        let mut synced = fields.clone();
                        synced.restrict_enrollments_to_course_dates = Some(r);
                        if r {
                            synced.start_at = s;
                            synced.conclude_at = e;
                        } else {
                            synced.enrollment_term_id = tid;
                        }
                        if &synced == fields {
                            return Ok(false);
                        }
                        cdb::update_course_full(&mut conn, course_id, &synced).await?;
                        return Ok(true);
                    }
                    cdb::update_course_homeroom_sync_dates(
                        &mut conn, course_id, r, s, e, tid, now,
                    )
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                }
            }
        }
    }
    Ok(false)
}

/// `flash[:error] = "Course creation failed"`, then the root redirect for
/// HTML or the errors with a 400.
fn create_failed(call: &Call, web: Option<&WebDestroy>, errors: Value) -> Outcome {
    let Some(w) = web else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, errors)));
    };
    let mut res = if w.accept_json {
        call.error(ApiError::Json(StatusCode::BAD_REQUEST, errors))
    } else {
        crate::redirect::found(&format!("{}/", call.origin))
    };
    crate::routes::accounts::reports_misc::add_flash_cookie(call, &w.headers, &mut res, "error", "Course creation failed");
    Ok(w.finish(res))
}

async fn render_created_course_json(
    call: &Call,
    course_id: i64,
    me: i64,
    course_end_include: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let includes: Vec<String> = [
        "start_at",
        course_end_include,
        "license",
        "is_public",
        "is_public_to_auth_users",
        "public_syllabus",
        "public_syllabus_to_auth",
        "allow_student_assignment_edits",
        "allow_wiki_comments",
        "allow_student_forum_attachments",
        "open_enrollment",
        "self_enrollment",
        "root_account_id",
        "account_id",
        "public_description",
        "restrict_enrollments_to_course_dates",
        "hide_final_grades",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let need = Need {
        course: Some(course_id),
        course_json: vec![course_id],
        viewer: Some(me),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    crate::routes::courses::apply_test_mode_default_tz(call, &mut rows);
    let mut perm = Perm::load(
        call,
        &rows.policy_scope(Some(me), call.ctx.domain_root_account.id),
    )
    .await?;
    let body = perm
        .ask(|p| {
            let v = view(call, p, &rows);
            v.course_json(&CourseArgs {
                course: course_id,
                includes: &includes,
                enrollments: None,
                prefer_friendly_name: false,
            })
        })
        .await??;
    Ok(call.json(Value::Object(body)))
}

fn set_course_setting(yaml_entries: &mut Vec<(YamlVal, YamlVal)>, key: &str, val: Option<YamlVal>) {
    if let Some(pos) = yaml_entries.iter().position(|(k, _)| match k {
        YamlVal::Symbol(s) | YamlVal::Str(s) => s == key,
        _ => false,
    }) {
        match val {
            Some(v) => yaml_entries[pos].1 = v,
            None => {
                yaml_entries.remove(pos);
            }
        }
    } else if let Some(v) = val {
        yaml_entries.push((YamlVal::Symbol(key.to_string()), v));
    }
}

/// `@course.changes` lists the columns `@course.attributes = params_for_update`
/// sets in the request's param order (the API's `end_at`, moved to
/// `conclude_at`, goes last). Columns the action assigns itself, before
/// that, keep their places.
fn order_by_assignment(changes: &mut Map<String, Value>, cm: &indexmap::IndexMap<String, Param>, api_req: bool) {
    const EXPLICIT: &[&str] = &[
        "account_id", "root_account_id", "enrollment_term_id", "grading_standard_id", "storage_quota",
        "group_weighting_scheme", "sis_source_id", "sis_course_id", "syllabus_body",
    ];
    let position = |k: &str| -> Option<usize> {
        if EXPLICIT.contains(&k) {
            return None;
        }
        if k == "conclude_at" && api_req && cm.contains_key("end_at") {
            return Some(usize::MAX);
        }
        cm.get_index_of(k)
    };
    let keys: Vec<String> = changes.keys().cloned().collect();
    let slots: Vec<usize> = (0..keys.len()).filter(|&i| position(&keys[i]).is_some()).collect();
    let mut assigned: Vec<&String> = slots.iter().map(|&i| &keys[i]).collect();
    assigned.sort_by_key(|k| position(k));
    let mut order = keys.clone();
    for (slot, key) in slots.iter().zip(assigned) {
        order[*slot] = key.clone();
    }
    let mut old = std::mem::take(changes);
    for k in order {
        if let Some(v) = old.remove(&k) {
            changes.insert(k, v);
        }
    }
}

/// `CoursePacing::RemoveOverridesService.call(id)` run inline: each
/// "Course Pacing" ADHOC override is destroyed (an already deleted one saves
/// nothing but still touches its assignment), then the assignments'
/// due dates are recomputed with grades.
pub(crate) async fn remove_pacing_overrides_inline(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    overrides: &[(i64, i64, String)],
    zone: &crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mut assignments: Vec<i64> = Vec::new();
    for (ov, aid, state) in overrides {
        if !assignments.contains(aid) {
            assignments.push(*aid);
        }
        if state == "deleted" {
            // a deleted override's `destroy` saves nothing new, but its
            // `after_save :touch_assignment` and smart alert cleanup run
            canvas_db::checkpoint_writes::touch_assignment(pool, *aid, now).await?;
            canvas_db::checkpoint_writes::delete_override_smart_alert(pool, *ov).await?;
        } else {
            crate::routes::assignments::overrides::destroy_override_rows(pool, *ov, *aid, &crate::routes::assignments::overrides::RELOADED_DESTROY_LEAD, zone, now).await?;
        }
    }
    let run = canvas_db::assignment_slm::SlmRun {
        course_id,
        root_account_id,
        assignment_ids: &assignments,
        update_grades: true,
        deprioritize_nonactive: false,
        checkpoints: false,
        executing_user: None,
        late_policy: true,
    };
    crate::routes::assignments::slm::recompute(pool, &run, now).await
}

pub(super) async fn release_mastery_paths_inline(
    pool: &canvas_db::PgPool, course: i64, root: i64, zone: &crate::routes::calendar::tz::CalTz, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as av;
    let (assignments, quizzes) = cdb::release_mastery_paths(pool, course, now).await?;
    for &id in &assignments {
        canvas_db::assignments_store::touch_assignment_group_of(pool, id, now).await?;
        let mut attrs = av::load_attrs(pool, id).await.map_err(Fallback::after_write)?;
        attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
        let text = attrs.version_yaml(&["context_id", "only_visible_to_overrides", "context_type", "title", "points_possible", "workflow_state"]);
        av::insert_version_now(pool, id, &text, now).await?;
    }
    for id in quizzes {
        let mut attrs = av::load_table_attrs(pool, "quizzes", id).await.map_err(Fallback::after_write)?;
        attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
        // The quiz save callbacks read these attributes before SimplyVersioned
        // enumerates the remaining columns in schema order.
        let text = attrs.version_yaml(&[
            "context_id", "only_visible_to_overrides", "context_type", "title", "points_possible",
            "workflow_state", "description", "cant_go_back", "show_correct_answers_last_attempt",
            "assignment_id", "require_lockdown_browser_for_results", "question_count", "due_at",
            "lock_at", "unlock_at",
        ]);
        canvas_db::quizzes_store::insert_quiz_version(pool, id, &text, now).await?;
    }
    if !assignments.is_empty() {
        let run = canvas_db::assignment_slm::SlmRun {
            course_id: course, root_account_id: root, assignment_ids: &assignments, update_grades: true,
            deprioritize_nonactive: false, checkpoints: false, executing_user: None, late_policy: true,
        };
        crate::routes::assignments::slm::recompute(pool, &run, now).await?;
    }
    Ok(())
}

/// `disable_conditional_release`: `ConditionalRelease::Service
/// .delay_if_production(priority: LOW, n_strand: ["conditional_release_unassignment",
/// root]).release_mastery_paths_content_in_course(course)`.
pub(super) async fn enqueue_release_mastery_paths(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let root_gid = if default_shard == 0 {
        root_account_id
    } else {
        default_shard * canvas_core::id::IDS_PER_SHARD + root_account_id
    };
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("ConditionalRelease::Service", "release_mastery_paths_content_in_course")
            .arg(RubyValue::ActiveRecord { class: "Course".into(), id: course_id }),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N("conditional_release_unassignment".into(), Some(root_gid.to_string())),
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    ruby_jobs::enqueue(conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `CoursePacing::RemoveOverridesService.delay_if_production(priority:
/// LOW, n_strand: ["course_pacing_remove_overrides", root]).call(id)`.
pub(crate) async fn enqueue_remove_pacing_overrides(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let root_gid = if default_shard == 0 {
        root_account_id
    } else {
        default_shard * canvas_core::id::IDS_PER_SHARD + root_account_id
    };
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("CoursePacing::RemoveOverridesService", "call").arg(RubyValue::Int(course_id)),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N("course_pacing_remove_overrides".into(), Some(root_gid.to_string())),
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    ruby_jobs::enqueue(conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `handle_horizon_activation`: `delay(n_strand: ["horizon_content_discovery",
/// root], singleton: "horizon_content_discovery:<course>").ingest_horizon_content`.
pub(crate) async fn enqueue_horizon_activation(
    conn: &mut canvas_db::PgConnection,
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let global = |id: i64| if default_shard == 0 { id } else { default_shard * canvas_core::id::IDS_PER_SHARD + id };
    let job = RubyJob::PerformableMethod(PerformableMethod::on_record("Course", course_id, "ingest_horizon_content"));
    let opts = RubyOptions {
        strand: Strand::N("horizon_content_discovery".into(), Some(global(root_account_id).to_string())),
        singleton: Some(format!("horizon_content_discovery:{}", global(course_id))),
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    ruby_jobs::enqueue(conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

fn derive_course_code(name: &str) -> String {
    let parts: Vec<&str> = name
        .split(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'))
        .collect();
    let mut res: Vec<&str> = Vec::new();
    if let Some(&first) = parts.first() {
        res.push(first);
    }
    if parts.len() > 1 {
        if let Some(&with_digit) = parts[1..].iter().find(|s| s.bytes().any(|b| b.is_ascii_digit())) {
            res.push(with_digit);
        }
    }
    res.join(" ")
}

// ============================================================================
// `DELETE /api/v1/courses/:id` (`courses#destroy`)
// ============================================================================

async fn api_destroy_action(call: Call, raw_id: String, lang: Option<String>, web: Option<WebDestroy>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(w) = &web {
        if call.ctx.login.is_none() {
            return super::web_require_user(&call, w.accept_json);
        }
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, strip_json(&raw_id), true).await? {
        Ok(c) => c,
        // `find_course_full` answers a missing course with `Fallback::NOT_FOUND`
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let event = call.params.get("event").unwrap_or("");
    let source = if web.is_some() { "manual" } else { "api" };
    if web.is_none() && event != "delete" && event != "conclude" {
        return Ok(bad_request_msg(
            &call,
            "Only \"delete\" and \"conclude\" events are allowed.",
        ));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    // `permission_for_event`: no other event grants anything
    let right = match event {
        "delete" => "delete",
        "conclude" => "manage_courses_conclude",
        _ => "nothing",
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = right != "nothing"
        && perm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
            .await?;
    if !allowed || right == "nothing" {
        if let Some(w) = &web {
            return super::web_refuse_at(&call, w.accept_json, ErrorAt { no_badge: true, ..ErrorAt::new("Course", course.id, None) });
        }
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if event == "delete" {
        if course.template {
            if let Some(w) = &web {
                return web_destroy_answer(&call, w, "delete", false, "Course cannot be deleted");
            }
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "delete": false }),
            )));
        }
        delete_course(&call, &course, me, source, true).await?;
        if let Some(w) = &web {
            return web_destroy_answer(&call, w, "delete", true, "Course successfully deleted");
        }
        return Ok(call.json(json!({ "delete": true })));
    }

    // write-safety-reset: the delete branch above returns
    // `event == "conclude"`: on `completed` or `deleted`, `@course.complete` is a no-op
    // workflow transition, but Rails still records the `concluded` audit row and touches `me`.
    if !matches!(course.workflow_state.as_str(), "created" | "claimed" | "available") {
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let _ = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: course.account_id,
                course_id: course.id,
                data_json: "{}",
                event_source: source,
                event_type: "concluded",
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
        cdb::touch_user(&mut tx, me, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        tx.commit().await.map_err(crate::api::Fallback::after_write)?;
        if let Some(w) = &web {
            return web_destroy_answer(&call, w, "conclude", true, "Course successfully concluded");
        }
        return Ok(call.json(json!({ "conclude": true })));
    }
    conclude_course(&call, &course, me, source, true).await?;
    if let Some(w) = &web {
        return web_destroy_answer(&call, w, "conclude", true, "Course successfully concluded");
    }
    Ok(call.json(json!({ "conclude": true })))
}

/// `Course#destroy` (`destroy`) or courses#update's `process_event(:delete)`:
/// `update_enrolled_users`, the deleted state and its `deleted` audit row.
async fn delete_course(call: &Call, course: &cdb::CourseFull, me: i64, source: &str, destroy: bool) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let has_enrollments = cdb::course_has_any_enrollments(pool, course.id).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let mut gained_roots: Vec<(i64, usize)> = Vec::new();
    if has_enrollments {
        // `update_enrolled_users` in the course's before_save, and its
        // `User.update_account_associations(user_ids)` (inline outside production)
        let user_ids = cdb::delete_course_enrollments(&mut tx, course.id).await?;
        for &uid in &user_ids {
            let fake = crate::auth::is_fake_student(pool, uid).await.map_err(Fallback::after_write)?;
            let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, uid, fake, now)
                .await
                .map_err(Fallback::after_write)?;
            gained_roots.push((uid, gained));
        }
    }
    cdb::delete_course_in_tx(&mut tx, course.id, destroy, now)
        .await
        .map_err(Fallback::after_write)?;
    let audit_uuid = random_uuid();
    let req_id = random_uuid();
    let inserted = cdb::insert_course_audit_record(
        &mut tx,
        &CourseAuditRecord {
            uuid: &audit_uuid,
            account_id: course.account_id,
            course_id: course.id,
            data_json: "{}",
            event_source: source,
            event_type: "deleted",
            request_id: &req_id,
            user_id: Some(me),
            created_at: now,
        },
    )
    .await
    .map_err(Fallback::after_write)?;
    if !inserted {
        let _ = tx.rollback().await;
        return Err(Fallback::AFTER_WRITE);
    }
    // courses#destroy's `@current_user.touch`
    if destroy {
        cdb::touch_user(&mut tx, me, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    for (uid, gained) in gained_roots {
        crate::routes::users::sync_new_roots_at(pool, now, uid, gained).await?;
    }
    if has_enrollments {
        // the after_commit enrollment and user touches
        cdb::touch_course_enrollments_and_users(pool, course.id, now).await?;
    }
    Ok(())
}

/// `@course.complete` and what courses#destroy and courses#update do after
/// it: the default grading standard, the `concluded` audit row and, for
/// destroy (`touch_me`), `@current_user.touch`.
async fn conclude_course(call: &Call, course: &cdb::CourseFull, me: i64, source: &str, touch_me: bool) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // a temporary enrollment past its end isn't expired here: the states are
    // recalculated against the completed course
    let has_enrollments = cdb::course_has_any_enrollments(pool, course.id).await?;
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let root_gs = chain.last().and_then(|a| a.grading_standard_id);
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let default_acct_gs_flag =
        flag_enabled(call, ContextRef::Account(site_admin), "default_account_grading_scheme")
            .await?;
    let mut set_gs: Option<i64> = None;
    let mut snapshot_assignments = false;
    if course.grading_standard_id.is_none() {
        if default_acct_gs_flag && root_gs.is_some() {
            set_gs = root_gs;
        } else if root_gs.is_none() {
            snapshot_assignments = true;
        }
    }
    let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
    cdb::conclude_course_in_tx(&mut tx, course.id, set_gs, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    // `update_enrolled_users`; `clear_cached_available_slots!` only clears a cache key
    cdb::delete_current_appointment_participants(&mut tx, course.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if snapshot_assignments {
        cdb::set_concluded_assignments_grading_standard(&mut tx, course.id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }

    let audit_uuid = random_uuid();
    let req_id = random_uuid();
    let inserted = cdb::insert_course_audit_record(
        &mut tx,
        &CourseAuditRecord {
            uuid: &audit_uuid,
            account_id: course.account_id,
            course_id: course.id,
            data_json: "{}",
            event_source: source,
            event_type: "concluded",
            request_id: &req_id,
            user_id: Some(me),
            created_at: now,
        },
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    if !inserted {
        let _ = tx.rollback().await;
        return Err(Fallback::AFTER_WRITE);
    }
    if touch_me {
        cdb::touch_user(&mut tx, me, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    if has_enrollments {
        // As Rails runs it: `update_enrollment_states_if_necessary` recalculates
        // every state against the completed course first; `update_enrolled_users`
        // then completes the active/invited enrollments, and its state update
        // re-reads that scope after the flip and matches nothing. Then the
        // after_commit enrollment and user touches.
        recalculate_course_enrollment_states(pool, course.id, now).await.map_err(Fallback::after_write)?;
        cdb::complete_course_enrollments(pool, course.id, now).await?;
        cdb::touch_course_enrollments_and_users(pool, course.id, now).await?;
    }
    Ok(())
}

/// The web `courses#destroy`'s answer: `flash[:notice]`, then a dashboard
/// redirect for HTML or `{ event => success }` (400 when it failed).
fn web_destroy_answer(call: &Call, w: &WebDestroy, event: &str, success: bool, notice: &str) -> Outcome {
    let mut res = if w.accept_json {
        let mut body = Map::new();
        body.insert(event.to_string(), Value::Bool(success));
        let status = if success { StatusCode::OK } else { StatusCode::BAD_REQUEST };
        let mut r = call.json(Value::Object(body));
        *r.status_mut() = status;
        r
    } else {
        crate::redirect::found(&format!("{}/", call.origin))
    };
    crate::routes::accounts::reports_misc::add_flash_cookie(call, &w.headers, &mut res, "notice", notice);
    Ok(w.finish(res))
}

// ============================================================================
// `PUT /api/v1/accounts/:account_id/courses` (`courses#batch_update`)
// ============================================================================

async fn api_batch_update_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = crate::api::find::account_id(&call.ctx, &raw_account).await?.map(GlobalId) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, gid.0).await?;
    if chain.first().is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let event_opt = call.params.get("event");
    let right = if event_opt == Some("undelete") {
        "undelete_courses"
    } else {
        "manage_courses_admin"
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(gid.0), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.accounts[&AccountId(gid.0)], Some(UserId(me)), right))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let course_ids = call.params.list("course_ids");
    if course_ids.is_empty() && !matches!(call.params.value("course_ids"), Some(Param::List(_))) {
        return Ok(bad_request_msg(&call, "must specify course_ids[]"));
    }
    let mapped_ids = crate::api::find::map_course_ids(&call, &course_ids).await?;
    if mapped_ids.len() > 500 {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "message": "course batch size limit (500) exceeded" }),
        )));
    }
    let Some(ev) = event_opt else {
        return Ok(bad_request_msg(&call, "need to specify event"));
    };
    if !matches!(ev, "offer" | "conclude" | "delete" | "undelete") {
        return Ok(bad_request_msg(&call, "invalid event"));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let mut prog = progress::create(&mut conn, "course_batch_update", "Account", gid.0, None, now)
        .await
        .map_err(Fallback::after_write)?;
    cdb::set_progress_completion(&mut conn, prog.id, 0.0)
        .await
        .map_err(Fallback::after_write)?;
    prog.completion = Some(0.0);

    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("Course", "do_batch_update")
            .arg(RubyValue::ActiveRecord { class: "Progress".into(), id: prog.id })
            .arg(RubyValue::ActiveRecord { class: "User".into(), id: me })
            .arg(RubyValue::Array(mapped_ids.into_iter().map(RubyValue::UInt).collect()))
            .arg(RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("event".into()),
                RubyValue::Str(ev.to_string()),
            )]))
            .arg(RubyValue::Symbol("api".into()))
            // `Course.batch_update` delays from the class itself
            .sender(ruby_jobs::Sender::SelfObject),
    );
    let opts = RubyOptions {
        shard_id,
        ..RubyOptions::default()
    };
    let enqueued = ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    let job_id_str = enqueued.id().map(|id| id.to_string());
    cdb::set_progress_user_and_job(&mut conn, prog.id, me, job_id_str.as_deref(), now)
        .await
        .map_err(Fallback::after_write)?;
    prog.user_id = Some(me);
    prog.delayed_job_id = job_id_str;

    Ok(call.json(prog.json(None, &call.origin)))
}

// ============================================================================
// `POST /api/v1/courses/:course_id/reset_content` (`courses#reset_content`)
// ============================================================================

async fn api_reset_content_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "reset_content",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let is_blueprint = !cdb::master_course_ids(pool, &[course.id]).await?.is_empty();
    if is_blueprint || course.template {
        return Ok(bad_request_msg(
            &call,
            "cannot reset_content on a blueprint or template course",
        ));
    }

    match reset_course(&call, &course, me, "api").await? {
        Ok(new_id) => render_course_json(&call, new_id, me, &[]).await,
        Err(res) => Ok(res),
    }
}

/// `POST /courses/:course_id/reset`: [`reset_course`], then
/// `redirect_to course_settings_path(@new_course.id)`.
pub async fn web_reset_content(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        english(&call, lang.as_deref()).await?;
        if call.ctx.login.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let course = match find_course_full(&call, &course_id, true).await? {
            Ok(c) => c,
            // `find_course_full` answers a missing course with `Fallback::NOT_FOUND`
            Err(res) => return Ok(res),
        };
        english_context_full(&call, &course).await?;
        let me = call.ctx.login.as_ref().unwrap().user.id;
        let pool = call.ctx.app.db.default_pool();
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(course.id)],
            accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let allowed = perm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "reset_content"))
            .await?;
        if !allowed {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
        }
        if course.template || !cdb::master_course_ids(pool, &[course.id]).await?.is_empty() {
            return Ok(bad_request_msg(&call, "cannot reset_content on a blueprint or template course"));
        }
        match reset_course(&call, &course, me, "manual").await? {
            Ok(new_id) => Ok(crate::routes::auth::login_redirect::cache_buster(
                xhr,
                crate::redirect::found(&format!("{}/courses/{new_id}/settings", call.origin)),
            )),
            Err(res) => Ok(res),
        }
    })
    .await
}

/// Ruby `present?` for a decoded yaml value.
fn yaml_present(v: &YamlVal) -> bool {
    match v {
        YamlVal::Nil | YamlVal::Bool(false) => false,
        YamlVal::Str(s) => !s.trim().is_empty(),
        YamlVal::Array(a) => !a.is_empty(),
        YamlVal::Hash(h) | YamlVal::HashWithIndifferentAccess(h) => !h.is_empty(),
        _ => true,
    }
}

/// `after_create :copy_from_course_template`: an importing course copy of
/// the account's template, queued.
async fn queue_course_template_copy(
    call: &Call,
    course_id: i64,
    template_id: i64,
    root_account_id: i64,
    root_settings: Option<&str>,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // `initiated_source:` goes in with `new`, before the other settings
    let ms_entries = vec![
        (
            RubyValue::Str("initiated_source".into()),
            RubyValue::Symbol("course_template".into()),
        ),
        (RubyValue::Str("source_course_id".into()), RubyValue::Int(template_id)),
        (RubyValue::Str("import_immediately".into()), RubyValue::Bool(true)),
        // hashes stored in `migration_settings` become indifferent
        (
            RubyValue::Str("copy_options".into()),
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]),
        ),
        (
            RubyValue::Str("migration_ids_to_import".into()),
            RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("copy".into()),
                RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]),
            )]),
        ),
    ];
    let ms_yaml = crate::routes::migrations::encode_hwia(ms_entries);
    let mut cm_row = mdb::insert_content_migration(
        pool,
        &NewContentMigration {
            context_type: "Course",
            context_id: course_id,
            user_id: None,
            workflow_state: "importing",
            migration_type: "course_copy_importer",
            migration_settings: Some(&ms_yaml),
            source_course_id: Some(template_id),
            root_account_id,
            started_at: None,
            finished_at: None,
            now,
        },
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    if let Some(plugin) =
        crate::routes::migrations::find_migration_plugin("course_copy_importer")
    {
        crate::routes::migrations::queue_content_migration(
            call,
            &mut cm_row,
            plugin,
            root_settings,
        )
        .await?;
    }
    Ok(())
}

/// `Course#reset_content` plus `Auditors::Course.record_reset`. The create
/// callbacks that would change the copied columns fall back.
async fn reset_course(
    call: &Call,
    course: &cdb::CourseFull,
    me: i64,
    source: &str,
) -> Result<Result<i64, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let accounts = cdb::account_chain(pool, course.account_id).await?;
    let chain: Vec<i64> = accounts.iter().map(|a| a.id).collect();
    let src = cdb::reset_source(pool, course.id, &chain)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    // `account.effective_course_template` (the association, any state)
    let template = match accounts.iter().find_map(|a| a.course_template_id).filter(|&id| id != 0) {
        Some(tid) if src.course_template => cdb::course_by_id(pool, tid).await?,
        _ => None,
    };
    // `validate_not_on_siteadmin` fails the new course's `save!`, which
    // rolls the whole reset back
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if site_admin == Some(course.root_account_id) {
        if source == "api" {
            // `api_error_json`: a rescued `RecordInvalid` is a 422
            let msg = "Courses cannot be created on the site_admin account.";
            return Ok(Err(crate::api::error::record_invalid(call, &[("root_account_id", msg, msg)])));
        }
        return Err(Fallback::raised(
            "ActiveRecord::RecordInvalid",
            "Validation failed: Root account Courses cannot be created on the site_admin account.".into(),
        ));
    }
    // the new course keeps the old code; only a missing one is generated
    let generated_code = if src.self_enrollment.unwrap_or(false) && !src.has_self_enrollment_code
        && super::self_enroll::allowed(accounts.iter().map(|a| a.settings.as_deref()), course.sis_source_id.is_some())
    {
        super::self_enroll::generate_code(pool).await?
    } else {
        None
    };
    let root = ContextRef::Account(course.root_account_id);
    let horizon = super::settings::resolve_inherited_bool(&accounts, "horizon_account", false)?.0
        && flag_enabled(call, ContextRef::Account(course.account_id), "horizon_course_setting").await?;
    let career_only = course.career_learning_library_only && horizon
        && flag_enabled(call, root.clone(), "horizon_learning_library_ms2").await?;

    // Both saves run assert_defaults and validate_license. Only the new
    // course is changing its weighting scheme and running before_create.
    let raw_name = src.name.as_deref().unwrap_or_default();
    let name = if raw_name.trim().is_empty() { "Unnamed Course".to_owned() } else { raw_name.replace('\r', "") };
    let course_code = src.course_code.filter(|s| !s.is_empty()).unwrap_or_else(|| derive_course_code(&name));
    let mut settings = super::settings::decode_settings_yaml(src.settings.as_deref())?;
    let format = get_yaml_val(&settings, "course_format").and_then(YamlVal::as_str);
    let old_settings = if format.is_some_and(|f| !matches!(f, "on_campus" | "online" | "blended")) {
        set_course_setting(&mut settings, "course_format", None);
        Some(yaml::encode(&YamlVal::Hash(settings.clone())))
    } else {
        None
    };
    let before_create = settings.clone();
    if src.group_weighting_scheme.as_deref() == Some("percent") {
        set_course_setting(&mut settings, "show_total_grade_as_points", Some(YamlVal::Bool(false)));
    }
    // `snapshot_account_default_discussion_settings` (before_create)
    if let Some(tpl) = &template
        && flag_enabled(call, root.clone(), "default_discussion_options").await?
    {
        let tpl_settings = super::settings::decode_settings_yaml(tpl.settings.as_deref())?;
        let use_default = get_yaml_val(&tpl_settings, "use_default_discussion_settings")
            .is_some_and(|v| !matches!(v, YamlVal::Nil | YamlVal::Bool(false)));
        set_course_setting(&mut settings, "use_default_discussion_settings", Some(YamlVal::Bool(use_default)));
        if let Some(d) = get_yaml_val(&tpl_settings, "default_discussion_settings").filter(|d| yaml_present(d)) {
            set_course_setting(&mut settings, "default_discussion_settings", Some(d.clone()));
        }
    }
    if flag_enabled(call, root.clone(), "restrict_quantitative_data").await?
        && super::settings::resolve_inherited_bool(&accounts, "restrict_quantitative_data", false)? == (true, true)
    {
        set_course_setting(&mut settings, "restrict_quantitative_data", Some(YamlVal::Bool(true)));
    }
    let defaults = cdb::ResetDefaults {
        name,
        course_code,
        old_settings,
        new_settings: (settings != before_create).then(|| yaml::encode(&YamlVal::Hash(settings))),
        horizon,
        career_only,
        generated_code,
    };
    let reset_uuid = flag_enabled(call, root, "reset_uuid_on_course_reset").await?;
    let now = call.ctx.clock.now_naive();
    let fresh_uuid = crate::file_store::generate_uuid();
    let workflow_state = if src.has_admins { "claimed" } else { "created" };

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let (new_id, user_ids) = cdb::reset_course_content(
        &mut tx, course.id, course.root_account_id, &chain, workflow_state, reset_uuid, &fresh_uuid, defaults, now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let req_id = crate::routes::courses::settings::random_uuid();
    for (cid, event, data) in [
        (new_id, "reset_from", json!({ "reset_from": course.id })),
        (course.id, "reset_to", json!({ "reset_to": new_id })),
    ] {
        let audit_uuid = crate::routes::courses::settings::random_uuid();
        let data_json = data.to_string();
        let inserted = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: course.account_id,
                course_id: cid,
                data_json: &data_json,
                event_source: source,
                event_type: event,
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(Fallback::after_write)?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback::AFTER_WRITE);
        }
    }
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    if let Some(tpl) = &template {
        let root_settings = accounts.last().and_then(|a| a.settings.clone());
        queue_course_template_copy(call, new_id, tpl.id, course.root_account_id, root_settings.as_deref())
            .await
            .map_err(Fallback::after_write)?;
    }
    // after commit: `User.touch_and_clear_cache_keys(user_ids, :enrollments)`
    let mut conn = pool.acquire().await.map_err(crate::api::Fallback::after_write)?;
    cdb::touch_users(&mut conn, &user_ids, now).await.map_err(Fallback::after_write)?;
    // the new course's `after_commit :update_cached_due_dates` (its
    // `enrollment_term_id` changed from nil): `recompute_student_scores`,
    // inline outside production. Its assignments stayed behind, so
    // `SubmissionLifecycleManager.recompute_course` has nothing to do.
    let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, new_id)
        .await
        .map_err(Fallback::after_write)?;
    canvas_db::grade_calculator::recompute_final_score(pool, &students, new_id, now, Default::default())
        .await
        .map_err(Fallback::after_write)?;
    Ok(Ok(new_id))
}

// ============================================================================
// Event-only course state transitions (`offer` / `claim` / `conclude` / `delete` / `undelete`)
// ============================================================================

fn render_event_halt(
    call: &Call,
    course_id: i64,
    ev: &str,
    state: &str,
    api_req: bool,
    headers_opt: Option<&HeaderMap>,
    accept_json: bool,
) -> Outcome {
    if !api_req && !accept_json {
        return render_web_update_redirect(
            call,
            course_id,
            headers_opt,
            "error",
            "There was an error saving the changes to the course",
            false,
        );
    }
    let msg = format!("There is no event {ev} defined for the {state} state");
    Ok(call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({
            "errors": {
                "workflow_state": [{
                    "attribute": "workflow_state",
                    "message": msg,
                    "type": msg,
                }]
            }
        }),
    )))
}

/// Whether the Course workflow defines `event` in `state`.
fn transitions(event: &str, state: &str) -> bool {
    matches!(
        (state, event),
        ("created", "claim" | "offer" | "complete" | "delete")
            | ("claimed", "offer" | "complete" | "delete")
            | ("available", "complete" | "claim" | "delete")
            | ("completed", "unconclude" | "offer" | "claim" | "delete")
            | ("deleted", "undelete")
    )
}

/// `verified_user_check`'s `render_unverified_error` for a signed-in user:
/// JSON 401, else `flash[:warning]` and `redirect_back_or_to root_url`.
async fn render_unverified_error(call: &Call, json: bool, headers: Option<&HeaderMap>) -> Outcome {
    if json {
        let mut res = call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({
                "status": "unverified",
                "errors": [{ "message": "user not authorized to perform that action until verifying email" }]
            }),
        ));
        // `set_no_cache_headers`
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    }
    let l = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
    let msg = crate::i18n::t_inferred(
        &l,
        "Complete registration by clicking the \u{201c}finish the registration process\u{201d} link sent to your email.",
        &[],
    );
    let root = format!("{}/", call.origin);
    let empty = HeaderMap::new();
    let to = crate::redirect::back_or(headers.unwrap_or(&empty), &call.origin, root.clone()).unwrap_or(root);
    crate::routes::auth::session_cookie::flash_redirect(&call.ctx, &to, "warning", &msg, true)
}

async fn handle_course_event_only(
    call: &Call,
    course: &canvas_db::courses_rows::CourseFull,
    me: i64,
    ev: &str,
    api_req: bool,
    accept_json: bool,
    headers_opt: Option<&HeaderMap>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_chain = cdb::account_chain(pool, call.ctx.domain_root_account.id).await?;
    let domain_root_settings =
        Settings::parse(domain_chain.last().and_then(|a| a.settings.as_deref()));
    if domain_root_settings.truthy("require_confirmed_email")
        && !cdb::user_has_active_email(pool, me).await?
    {
        return render_unverified_error(call, api_req || accept_json, headers_opt).await;
    }

    let perm_right = match ev {
        "offer" | "claim" => Some("manage_courses_publish"),
        "conclude" | "complete" => Some("manage_courses_conclude"),
        "delete" | "undelete" => Some("delete"),
        _ => None,
    };
    if let Some(right) = perm_right {
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(course.id)],
            accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let allowed = perm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
            .await?;
        if !allowed {
            return Ok(unauthorized(call));
        }
    }

    // Pre-check web response guards before any write so no Fallback can happen after commit.

    let norm_ev = if ev == "conclude" { "complete" } else { ev };
    let is_non_event = matches!(
        (norm_ev, course.workflow_state.as_str()),
        ("offer", "available")
            | ("claim", "claimed")
            | ("complete", "completed")
            | ("delete", "deleted")
    );
    if is_non_event {
        return render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json).await;
    }

    let now = call.ctx.clock.now_naive();
    let source = if api_req { "api" } else { "manual" };

    match norm_ev {
        "claim" => {
            if cdb::course_has_graded_student_submissions(pool, course.id).await? {
                if !api_req && !accept_json {
                    return render_web_update_redirect(
                        call,
                        course.id,
                        headers_opt,
                        "error",
                        "Course cannot be unpublished if student submissions exist.",
                        false,
                    );
                }
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "errors": {
                            "workflow_state": [{
                                "attribute": "workflow_state",
                                "message": "Course cannot be unpublished if student submissions exist.",
                                "type": "Course cannot be unpublished if student submissions exist."
                            }]
                        }
                    }),
                )));
            }
            if !matches!(course.workflow_state.as_str(), "created" | "available" | "completed") {
                return render_event_halt(call, course.id, "claim", &course.workflow_state, api_req, headers_opt, accept_json);
            }
            let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
            cdb::set_course_workflow_state(&mut tx, course.id, "claimed", now)
                .await
                .map_err(Fallback::after_write)?;
            let audit_uuid = random_uuid();
            let req_id = random_uuid();
            let _ = cdb::insert_course_audit_record(
                &mut tx,
                &CourseAuditRecord {
                    uuid: &audit_uuid,
                    account_id: course.account_id,
                    course_id: course.id,
                    data_json: "{}",
                    event_source: source,
                    event_type: "claimed",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(Fallback::after_write)?;
            tx.commit().await.map_err(crate::api::Fallback::after_write)?;
            if course.workflow_state == "completed" {
                recalculate_course_enrollment_states(pool, course.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            cdb::touch_course_enrollments_and_users(pool, course.id, now)
                .await
                .map_err(Fallback::after_write)?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        "offer" => {
            if !matches!(course.workflow_state.as_str(), "created" | "claimed" | "completed") {
                return render_event_halt(call, course.id, "offer", &course.workflow_state, api_req, headers_opt, accept_json);
            }
            invite_uninvited_students(call, course.id).await?;
            let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
            cdb::set_course_workflow_state(&mut tx, course.id, "available", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let audit_uuid = random_uuid();
            let req_id = random_uuid();
            let _ = cdb::insert_course_audit_record(
                &mut tx,
                &CourseAuditRecord {
                    uuid: &audit_uuid,
                    account_id: course.account_id,
                    course_id: course.id,
                    data_json: "{}",
                    event_source: source,
                    event_type: "published",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
            tx.commit().await.map_err(crate::api::Fallback::after_write)?;
            if course.workflow_state == "completed" {
                recalculate_course_enrollment_states(pool, course.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            // `update_enrolled_users`' after_commit touches (a `workflow_state` change)
            cdb::touch_course_enrollments_and_users(pool, course.id, now)
                .await
                .map_err(Fallback::after_write)?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        "undelete" => {
            if course.workflow_state != "deleted" {
                return render_event_halt(call, course.id, "undelete", &course.workflow_state, api_req, headers_opt, accept_json);
            }
            let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
            cdb::set_course_workflow_state(&mut tx, course.id, "claimed", now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
            let audit_uuid = random_uuid();
            let req_id = random_uuid();
            let _ = cdb::insert_course_audit_record(
                &mut tx,
                &CourseAuditRecord {
                    uuid: &audit_uuid,
                    account_id: course.account_id,
                    course_id: course.id,
                    data_json: "{}",
                    event_source: source,
                    event_type: "restored",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
            tx.commit().await.map_err(crate::api::Fallback::after_write)?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        "complete" if matches!(course.workflow_state.as_str(), "created" | "claimed" | "available") => {
            conclude_course(call, course, me, source, false).await?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        "delete" => {
            delete_course(call, course, me, source, false).await?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        // no permission guards it, and no audit row follows
        "unconclude" if course.workflow_state == "completed" => {
            let mut tx = pool.begin().await?;
            cdb::unconclude_course_in_tx(&mut tx, course.id, now).await?;
            tx.commit().await.map_err(Fallback::after_write)?;
            recalculate_course_enrollment_states(pool, course.id, now)
                .await
                .map_err(Fallback::after_write)?;
            cdb::touch_course_enrollments_and_users(pool, course.id, now)
                .await
                .map_err(Fallback::after_write)?;
            render_course_update_success(call, course.id, me, api_req, headers_opt, accept_json)
                .await
                .map_err(|_| Fallback::AFTER_WRITE)
        }
        // write-safety-reset: the writes above are in the other arms
        // `process_event` on an event the state lacks: NoTransitionAllowed
        _ => render_event_halt(call, course.id, norm_ev, &course.workflow_state, api_req, headers_opt, accept_json),
    }
}

// ============================================================================
// PUT / PATCH /courses/:id (`courses#update` web, 34 reqs)
// ============================================================================

async fn web_update_action(
    call: Call,
    raw_id: String,
    is_post: bool,
    headers: HeaderMap,
    accept_json: bool,
    lang: Option<String>,
) -> Outcome {
    if is_post {
        let method_override = call
            .params
            .get("_method")
            .map(|m| m.to_ascii_lowercase());
        if method_override.as_deref() == Some("delete") {
            return api_destroy_action(call, raw_id, lang, Some(WebDestroy {
                xhr: headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest")),
                accept_json,
                headers,
            })).await;
        }
        if !matches!(method_override.as_deref(), Some("put" | "patch")) {
            // `resources :courses` has no bare POST member route
            return Err(Fallback::method_override_or_no_route(method_override.as_deref()));
        }
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course_full(&call, strip_json(&raw_id), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;
    let me = call.ctx.login.as_ref().unwrap().user.id;

    if call.params.boolean("for_reload") && !accept_json {
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(course.id)],
            accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let ok = perm
            .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "update_course_details"))
            .await?;
        if !ok {
            return Err(Fallback::unauthorized_at(ErrorAt { no_context: true, js_env_from_view: true, ..ErrorAt::default() }));
        }
        return render_web_update_redirect(
            &call,
            course.id,
            Some(&headers),
            "notice",
            "Course was successfully updated.",
            true,
        );
    }

    run_course_update(call, course, me, false, Some(headers), accept_json).await
}

// ============================================================================
// POST /courses/:course_id/update_nav (`courses#update_nav`, 1 req)
// ============================================================================

async fn update_nav_action(
    call: Call,
    raw_course: String,
    accept_json: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() && !accept_json {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_update_nav, can_manage_links) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, Some(UserId(me)), "update_nav"),
                p.grants(c, Some(UserId(me)), "manage_nav_menu_links"),
            )
        })
        .await?;
    if !can_update_nav {
        return Ok(unauthorized(&call));
    }
    let raw_tabs = call
        .params
        .get("tabs_json")
        .ok_or_else(|| Fallback::raised("TypeError", "Nil is not a valid JSON source.".into()))?;
    let parsed: Vec<Value> = serde_json::from_str(raw_tabs).map_err(|_| {
        Fallback::raised("JSON::ParserError", format!("unexpected token at '{raw_tabs}'"))
    })?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // `NavMenuLinkTabs.sync_course_links_with_tabs`
    let items: Vec<Value> = parsed.into_iter().filter(|v| !v.is_null()).collect();
    if items.iter().any(|v| !v.is_object()) {
        return Err(Fallback::raised("NoMethodError", "undefined method 'with_indifferent_access'".into()));
    }
    let chain: Vec<i64> = cdb::account_chain(pool, course.account_id).await?.iter().map(|a| a.id).collect();
    let (course_links, account_links) = cdb::course_nav_link_ids(pool, course.id, &chain).await?;
    // `tab_json_id_to_numeric_id`: `"nav_menu_link_<n>"` gives `n.to_i`
    let link_id = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("nav_menu_link_"))
            .map(crate::api::paginate::ruby_to_i)
    };
    let referenced: Vec<i64> = items.iter().filter_map(|t| link_id(t.get("id"))).collect();
    let to_delete: Vec<i64> = course_links.iter().copied().filter(|id| !referenced.contains(id)).collect();
    let (req_host, req_port) = {
        let (default, rest) = match call.origin.split_once("://") {
            Some(("https", r)) => (443, r),
            Some((_, r)) => (80, r),
            None => (80, call.origin.as_str()),
        };
        match rest.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().unwrap_or(default)),
            None => (rest.to_string(), default),
        }
    };
    let mut tx = pool.begin().await?;
    let mut yaml_tabs: Vec<YamlVal> = Vec::new();
    for item in &items {
        let obj = item.as_object().expect("checked above");
        let new_link_url = match obj.get("args") {
            Some(Value::Array(a)) => a.first().and_then(Value::as_str),
            _ => None,
        };
        let href_is_link = match obj.get("href") {
            Some(Value::String(h)) => h == "nav_menu_link_url",
            _ => false,
        };
        if obj.get("id").is_none_or(Value::is_null) {
            if href_is_link && new_link_url.is_some_and(|u| !u.trim().is_empty()) && can_manage_links {
                let url = crate::ruby_uri::strip_host(new_link_url.unwrap_or_default(), &req_host, req_port);
                let url = match url.find(|c| c != '/') {
                    Some(i) if i > 1 => format!("/{}", &url[i..]),
                    None if url.len() > 1 => "/".to_string(),
                    _ => url,
                };
                let label = obj.get("label");
                let id = create_course_nav_link(&call, &mut tx, &course, label, &url, now).await?;
                let mut entry = vec![(YamlVal::Str("id".into()), YamlVal::Str(format!("nav_menu_link_{id}")))];
                if let Some(h) = obj.get("hidden").filter(|h| !h.is_null()) {
                    entry.push((YamlVal::Str("hidden".into()), json_to_yaml(h)));
                }
                yaml_tabs.push(YamlVal::HashWithIndifferentAccess(entry));
            }
            continue;
        }
        if let Some(n) = link_id(obj.get("id"))
            && !course_links.contains(&n)
            && !account_links.contains(&n)
        {
            continue;
        }
        // kept as given, `with_indifferent_access`
        yaml_tabs.push(json_to_hwia(item));
    }
    if can_manage_links && !to_delete.is_empty() {
        cdb::delete_nav_links(&mut tx, &to_delete, now).await?;
    }
    tx.commit().await?;
    let encoded = yaml::encode(&YamlVal::Array(yaml_tabs));
    cdb::update_course_tab_configuration(pool, course.id, &encoded, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;

    if accept_json {
        Ok(call.json(json!({ "update_nav": true })))
    } else {
        Ok(crate::redirect::found(&format!(
            "{}/courses/{}/details",
            call.origin, course.id
        )))
    }
}

/// `NavMenuLink.create!` for a course: its validations (a failure raises
/// `RecordInvalid`, rolling the links back) and `validate_and_normalize_url`.
async fn create_course_nav_link(
    call: &Call,
    tx: &mut canvas_db::PgConnection,
    course: &cdb::CourseFull,
    label: Option<&Value>,
    url: &str,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let label = match label {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    };
    // the label and url validations; the 422 page shows no messages
    let mut invalid = label.trim().is_empty() || label.chars().count() > 255;
    let pool = call.ctx.app.db.default_pool();
    let mut normalized = url.to_string();
    if url.trim().is_empty() || url.chars().count() > 2048 {
        invalid = true;
    } else {
        let candidate = if url.starts_with("//") { format!("https:{url}") } else { url.to_string() };
        if let Some(rel) = candidate.strip_prefix('/') {
            let with_host = format!("https://canvas.instructure.com/{rel}");
            match crate::ruby_uri::validate_url_with_encoding(pool, &with_host).await? {
                Some(n) if n.starts_with("https://canvas.instructure.com/") => {
                    let rest = n["https://canvas.instructure.com".len()..].trim_start_matches('/');
                    normalized = format!("/{rest}");
                }
                _ => invalid = true,
            }
        } else {
            match crate::ruby_uri::validate_url_with_encoding(pool, &candidate).await? {
                Some(n) => normalized = n,
                None => invalid = true,
            }
        }
    }
    if invalid {
        // `update_nav` is outside the API: Rails' unreported 422 page, in
        // the course
        crate::after_write::note_error_at(ErrorAt::new("Course", course.id, None));
        return Err(Fallback::RECORD_INVALID);
    }
    Ok(cdb::insert_course_nav_link(tx, course.id, course.root_account_id, &label, &normalized, now).await?)
}

/// `Auditors::Course.remove_empty_changes`: drop a change whose values are
/// all `blank?` (nil, false, whitespace-only strings, empty collections).
pub(super) fn remove_empty_changes(changes: &mut Map<String, Value>) {
    fn blank(v: &Value) -> bool {
        match v {
            Value::Null | Value::Bool(false) => true,
            Value::String(s) => s.chars().all(char::is_whitespace),
            Value::Array(a) => a.is_empty(),
            Value::Object(o) => o.is_empty(),
            _ => false,
        }
    }
    changes.retain(|_, change| !matches!(change, Value::Array(a) if a.iter().all(blank)));
}

/// `valid_hexcode?` (`/^#?(\h{3}|\h{6})$/`), then `normalize_hexcode`, which
/// only adds a missing `#` (no case change, no expansion).
fn normalize_hex_color(raw: &str) -> Option<String> {
    let hex = raw.strip_prefix('#').unwrap_or(raw);
    if !matches!(hex.len(), 3 | 6) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(if raw.starts_with('#') { raw.to_string() } else { format!("#{raw}") })
}

fn parse_strict_bool(p: Option<&Param>) -> Option<bool> {
    match p {
        Some(Param::Bool(b)) => Some(*b),
        Some(Param::Str(s)) | Some(Param::Num(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "t" | "yes" | "y" | "on" => Some(true),
            "false" | "0" | "f" | "no" | "n" | "off" | "" => Some(false),
            _ => None,
        },
        Some(Param::Null) | None => Some(false),
        _ => None,
    }
}

/// `start_at=`/`conclude_at=` with a param: the time-zone-aware attribute
/// cast in `Time.zone`.
async fn parse_course_timestamp(call: &Call, p: Option<&Param>) -> Result<Option<NaiveDateTime>, Fallback> {
    match p {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s)) => {
            let zone = crate::time_parse::request_zone(&call.ctx).await?;
            Ok(crate::time_parse::ar_cast(&zone, s, call.ctx.clock.now_naive()))
        }
        _ => Ok(None),
    }
}

/// `JSON.parse(..).with_indifferent_access`: nested hashes (in arrays too)
/// convert as well.
fn json_to_hwia(v: &Value) -> YamlVal {
    match v {
        Value::Object(map) => YamlVal::HashWithIndifferentAccess(
            map.iter().map(|(k, v)| (YamlVal::Str(k.clone()), json_to_hwia(v))).collect(),
        ),
        Value::Array(arr) => YamlVal::Array(arr.iter().map(json_to_hwia).collect()),
        other => json_to_yaml(other),
    }
}

fn json_to_yaml(v: &Value) -> YamlVal {
    match v {
        Value::Null => YamlVal::Nil,
        Value::Bool(b) => YamlVal::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                YamlVal::Int(i)
            } else if let Some(f) = n.as_f64() {
                YamlVal::Float(f)
            } else {
                YamlVal::Str(n.to_string())
            }
        }
        Value::String(s) => YamlVal::Str(s.clone()),
        Value::Array(arr) => YamlVal::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(map) => YamlVal::Hash(
            map.iter()
                .map(|(k, v)| (YamlVal::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

/// `Course#invite_uninvited_students` (`do_offer`, run inline in test):
/// `invite!` on each `creation_pending` enrollment. Each enrollment loads its
/// course afresh, so its state is computed against the unpublished course.
/// Future-dated invitations receive a singleton reminder at availability.
async fn invite_uninvited_students(call: &Call, course_id: i64) -> Result<(), Fallback> {
    use canvas_db::enrollments_store as estore;
    let pool = call.ctx.app.db.default_pool();
    let ids = cdb::course_creation_pending_enrollment_ids(pool, course_id).await?;
    if ids.is_empty() {
        return Ok(());
    }
    let notify = estore::enrollment_notifications_exist(pool).await?;
    let course = estore::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let term = estore::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    let overrides = estore::term_overrides(pool, &[course.enrollment_term_id]).await?;
    let now = call.ctx.clock.now_naive();
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let settings = Settings::parse(course.settings.as_deref());
    let restricted = super::course_inherited_bool(&settings, &chain, "restrict_student_future_view", false)?;
    let mut plans = Vec::new();
    for id in ids {
        let e = estore::enrollment_in_course(pool, course_id, id).await?.ok_or(Fallback::NOT_FOUND)?;
        let sec = estore::section_by_id(pool, e.course_section_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let st = crate::routes::enrollments::compute_enrollment_state(
            "invited", &e.kind, e.start_at, e.end_at, &course, &sec, term.as_ref(), &overrides, now,
        );
        let remind = restricted && st.0 == "pending_invited" && e.self_enrolled != Some(true)
            && !(e.kind == "ObserverEnrollment" && canvas_db::notify_enrollment_rows::user_registered(pool, e.user_id).await?);
        // `invite!` saves with broadcasts: Enrollment Invitation or Registration
        let mut broadcast = crate::notifications_enrollment::EnrollmentBroadcast::default();
        if notify {
            let save = crate::notifications_enrollment::EnrollmentSave {
                user_id: e.user_id,
                user_registered: canvas_db::notify_enrollment_rows::user_registered(pool, e.user_id).await?,
                kind: &e.kind,
                self_enrolled: e.self_enrolled == Some(true),
                course_id,
                course_created: course.workflow_state == "created",
                root_account_id: course.root_account_id,
                section_id: e.course_section_id,
                new_record: false,
                was: Some(&e.workflow_state),
                state: "invited",
                effective: &st.0,
                re_send: false,
            };
            broadcast.plan(&call.ctx, &save).await?;
        }
        plans.push((e, st, broadcast, remind));
    }
    let mut tx = pool.begin().await?;
    let mut sends = Vec::new();
    for (e, (state, start, until), broadcast, remind) in plans {
        estore::update_enrollment_workflow_state(&mut *tx, e.id, "invited", None, now).await?;
        estore::upsert_enrollment_state(&mut *tx, e.id, e.root_account_id, &state, start, until, restricted && state == "pending_invited", now).await?;
        estore::touch_user(&mut *tx, e.user_id, now).await?;
        if remind && let Some(at) = until {
            let shard = canvas_db::default_shard_id(pool).await?;
            let gid = crate::routes::gradebook::global_id(shard, e.id);
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record(&e.kind, e.id, "re_send_confirmation_if_invited!")
                    .sender(ruby_jobs::Sender::SelfObject),
            );
            let opts = RubyOptions {
                run_at: Some(at),
                singleton: Some(format!("send_enrollment_invitations_{gid}")),
                shard_id: shard_id_from_default(shard),
                ..RubyOptions::default()
            };
            ruby_jobs::enqueue(&mut tx, &job, &opts, now).await.map_err(Fallback::after_write)?;
        }
        sends.push((e.id, broadcast));
    }
    tx.commit().await?;
    for (id, broadcast) in sends {
        broadcast.send(&call.ctx, id).await?;
    }
    Ok(())
}
