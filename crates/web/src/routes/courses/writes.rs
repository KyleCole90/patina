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
use canvas_db::courses_rows::{self as cdb, CourseAuditRecord, CourseUpdateFields};
use canvas_db::feature_flags::ContextRef;
use canvas_jobs::progress;
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::settings::{
    bad_request_msg, english_context_full, flag_enabled, get_yaml_val, param_to_bool, random_uuid,
    yaml_to_json,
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
    api::serve_json(app, req, move |call| api_create_action(call, account_id, lang)).await
}

pub async fn api_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| api_destroy_action(call, id, lang)).await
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
    api::serve_json(app, req, move |call| {
        web_update_action(call, id, is_post, headers, accept_json, lang)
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
    api::serve_json(app, req, move |call| update_nav_action(call, course_id, accept_json, lang)).await
}

// ============================================================================
// `PUT /api/v1/courses/:id` (`courses#update`)
// ============================================================================

const VALID_LICENSES: &[&str] = &[
    "private",
    "cc_by_nc_nd",
    "cc_by_nc_sa",
    "cc_by_nc",
    "cc_by_nd",
    "cc_by_sa",
    "cc_by",
    "public_domain",
];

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
    let params = &call.params;

    // `params[:offer]` sets `params[:course][:event] = :offer`
    let top_offer = params.has("offer") && param_to_bool(params.value("offer"))?;
    if params.has("override_sis_stickiness") || params.has("update_default_pages") || params.has("for_reload") {
        return Err(Fallback("course update special top-level param"));
    }

    let course_map = match params.value("course") {
        None => None,
        Some(Param::Hash(m)) => Some(m),
        Some(_) => return Err(Fallback("course param not a map")),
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
        return handle_course_event_only(&call, &course, me, ev, true).await;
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
        return Ok(unauthorized(&call));
    }

    // Content-only editors can only edit `syllabus_body`
    if !can_update {
        return Err(Fallback("course update content-only editor"));
    }

    let Some(cm) = course_map else {
        // No `course[...]` params: return course_json immediately (like Rails no-op update)
        return render_updated_course_json(&call, course.id, me).await;
    };

    // Check for any complex/callback-heavy field that should go to Rails
    for complex_key in [
        "syllabus_body",
        "account_id",
        "root_account_id",
        "term_id",
        "enrollment_term_id",
        "apply_assignment_group_weights",
        "group_weighting_scheme",
        "lock_all_announcements",
        "course_color",
        "default_due_time",
        "image_id",
        "image_url",
        "remove_image",
        "banner_image_id",
        "banner_image_url",
        "remove_banner_image",
        "start_at",
        "end_at",
        "conclude_at",
        "restrict_enrollments_to_course_dates",
        "disable_csp",
        "blueprint",
        "blueprint_restrictions",
        "use_blueprint_restrictions_by_object_type",
        "blueprint_restrictions_by_object_type",
        "course_visibility",
        "custom_course_visibility",
        "homeroom_course",
        "homeroom_course_id",
        "sync_enrollments_from_homeroom",
        "enable_course_paces",
        "horizon_course",
        "conditional_release",
        "template",
        "self_enrollment",
        "time_zone",
        "locale",
        "sis_course_id",
        "sis_source_id",
        "grading_standard_id",
        "grading_standard_enabled",
        "course_grading_standard_enabled",
        "career_learning_library_only",
        "friendly_name",
    ] {
        if cm.contains_key(complex_key) {
            return Err(Fallback("course update complex field"));
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let root_settings = Settings::parse(chain.last().and_then(|a| a.settings.as_deref()));

    // Check root account restrictions
    let prevent_rename = !can_manage_courses_admin
        && root_settings.truthy("prevent_course_renaming_by_teachers");

    // Parse existing YAML settings
    let mut yaml_entries: Vec<(YamlVal, YamlVal)> = match course.settings.as_deref() {
        None | Some("") => vec![],
        Some(raw_yaml) => match yaml::decode(raw_yaml) {
            Ok(YamlVal::Hash(entries)) | Ok(YamlVal::HashWithIndifferentAccess(entries)) => entries,
            Ok(YamlVal::Nil) => vec![],
            _ => return Err(Fallback("course settings non-hash YAML")),
        },
    };
    let old_entries = yaml_entries.clone();

    let mut set_yaml = |key: &str, val: Option<YamlVal>| {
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
        template: course.template,
        is_public: course.is_public,
        open_enrollment: course.open_enrollment,
        self_enrollment: course.self_enrollment,
        restrict_enrollments_to_course_dates: course.restrict_enrollments_to_course_dates,
        start_at: course.start_at,
        conclude_at: course.conclude_at,
        default_view: course.default_view.clone(),
        syllabus_body: course.syllabus_body.clone(),
        public_description: course.public_description.clone(),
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

    if !prevent_rename {
        if let Some(name) = get_str("name") {
            if name.len() > 255 {
                return Err(Fallback("course name length validation"));
            }
            if fields.name.as_deref() != Some(name.as_str()) {
                audit_changes.insert("name".into(), json!([fields.name, name]));
                fields.name = Some(name);
            }
        }
        if let Some(code) = get_str("course_code") {
            if code.len() > 255 {
                return Err(Fallback("course_code length validation"));
            }
            if fields.course_code.as_deref() != Some(code.as_str()) {
                audit_changes.insert("course_code".into(), json!([fields.course_code, code]));
                fields.course_code = Some(code);
            }
        }
    }

    if let Some(dv) = get_str("default_view") {
        if dv == "wiki" {
            return Err(Fallback("default_view=wiki front page check"));
        }
        if !dv.is_empty() && !VALID_DEFAULT_VIEWS.contains(&dv.as_str()) {
            return Err(Fallback("course default_view validation"));
        }
        let next = if dv.is_empty() { None } else { Some(dv) };
        if fields.default_view != next {
            audit_changes.insert("default_view".into(), json!([fields.default_view, next]));
            fields.default_view = next;
        }
    }

    if let Some(lic) = get_str("license") {
        let next = if lic.is_empty() { None } else { Some(lic) };
        if let Some(ref l) = next {
            if !VALID_LICENSES.contains(&l.as_str()) {
                return Err(Fallback("course license validation"));
            }
        }
        if fields.license != next {
            audit_changes.insert("license".into(), json!([fields.license, next]));
            fields.license = next;
        }
    }

    if cm.contains_key("grade_passback_setting") {
        if !can_manage_grades {
            return Ok(unauthorized(&call));
        }
        let gps = get_str("grade_passback_setting").unwrap_or_default();
        if !gps.is_empty() && gps != "nightly_sync" && gps != "disabled" {
            return Err(Fallback("invalid grade_passback_setting validation"));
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

    if cm.contains_key("is_public") {
        let b = param_to_bool(cm.get("is_public"))?;
        if fields.is_public != Some(b) {
            // Changing public visibility touches content via delay_if_production -> fallback if changed!
            return Err(Fallback("is_public changed touch_content"));
        }
    }
    if cm.contains_key("is_public_to_auth_users") {
        let b = param_to_bool(cm.get("is_public_to_auth_users"))?;
        let old = get_yaml_val(&old_entries, "is_public_to_auth_users").and_then(|v| v.as_bool()).unwrap_or(false);
        if b != old {
            return Err(Fallback("is_public_to_auth_users changed touch_content"));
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
        let next: Option<i32> = if raw_lim.is_empty() {
            None
        } else {
            let n: i32 = raw_lim.parse().map_err(|_| Fallback("non-int announcement limit"))?;
            if !(1..=15).contains(&n) {
                return Err(Fallback("announcement limit range validation"));
            }
            Some(n)
        };
        if fields.home_page_announcement_limit != next {
            audit_changes.insert("home_page_announcement_limit".into(), json!([fields.home_page_announcement_limit, next]));
            fields.home_page_announcement_limit = next;
        }
    }
    if can_manage_storage {
        if let Some(mb_s) = get_str("storage_quota_mb") {
            let mb: i64 = mb_s.parse().map_err(|_| Fallback("non-int storage_quota_mb"))?;
            if mb < 0 {
                return Err(Fallback("negative storage_quota_mb"));
            }
            let bytes = mb.checked_mul(1_000_000).ok_or(Fallback("storage_quota overflow"))?;
            if fields.storage_quota != Some(bytes) {
                audit_changes.insert("storage_quota".into(), json!([fields.storage_quota, bytes]));
                fields.storage_quota = Some(bytes);
            }
        } else if let Some(q_s) = get_str("storage_quota") {
            let q: i64 = q_s.parse().map_err(|_| Fallback("non-int storage_quota"))?;
            if fields.storage_quota != Some(q) {
                audit_changes.insert("storage_quota".into(), json!([fields.storage_quota, q]));
                fields.storage_quota = Some(q);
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
        let cf = get_str("course_format").filter(|s| !s.is_empty());
        if let Some(ref v) = cf {
            if !matches!(v.as_str(), "on_campus" | "online" | "blended") {
                return Err(Fallback("course_format validation"));
            }
        }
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
                                        "type": "Course cannot be unpublished if student submissions exist.",
                                        "message": "Course cannot be unpublished if student submissions exist."
                                    }]
                                }
                            }),
                        )));
                    }
                    if course.workflow_state != "available" {
                        return Err(Fallback("claim from non-available state"));
                    }
                    fields.workflow_state = "claimed".to_string();
                    mixed_event_audit = Some("claimed");
                }
                "offer" => {
                    if !matches!(course.workflow_state.as_str(), "created" | "claimed") {
                        return Err(Fallback("offer from non-unpublished state"));
                    }
                    if cdb::course_has_active_or_invited_enrollments(pool, course.id).await? {
                        return Err(Fallback("offer with invited enrollments notification"));
                    }
                    if !cdb::master_course_ids(pool, &[course.id]).await?.is_empty() {
                        return Err(Fallback("offer blueprint course"));
                    }
                    fields.workflow_state = "available".to_string();
                    mixed_event_audit = Some("published");
                }
                "undelete" => {
                    if course.workflow_state != "deleted" {
                        return Err(Fallback("undelete non-deleted course"));
                    }
                    fields.workflow_state = "claimed".to_string();
                    mixed_event_audit = Some("restored");
                }
                _ => return Err(Fallback("course update mixed event and fields")),
            }
        }
    }

    fields.settings_yaml = yaml::encode(&YamlVal::Hash(yaml_entries));
    let now = call.ctx.clock.now_naive();
    fields.updated_at = now;

    let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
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
                event_source: "api",
                event_type: ev_type,
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(|_| Fallback("course audit insert"))?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback("auditor_course_records partition missing"));
        }
    }
    if let Some(pm) = post_manually_opt {
        cdb::upsert_course_post_policy(&mut tx, course.id, pm, now)
            .await
            .map_err(|_| Fallback("upsert_course_post_policy"))?;
    }
    cdb::update_course_full(&mut tx, course.id, &fields)
        .await
        .map_err(|_| Fallback("update_course_full"))?;

    if !audit_changes.is_empty() {
        let audit_data = Value::Object(audit_changes).to_string();
        let audit_uuid = random_uuid();
        let req_id = random_uuid();
        let inserted = cdb::insert_course_audit_record(
            &mut tx,
            &CourseAuditRecord {
                uuid: &audit_uuid,
                account_id: fields.account_id,
                course_id: course.id,
                data_json: &audit_data,
                event_source: "api",
                event_type: "updated",
                request_id: &req_id,
                user_id: Some(me),
                created_at: now,
            },
        )
        .await
        .map_err(|_| Fallback("course audit insert"))?;
        if !inserted {
            let _ = tx.rollback().await;
            return Err(Fallback("auditor_course_records partition missing"));
        }
    }
    cdb::touch_user(&mut tx, me, now)
        .await
        .map_err(|_| Fallback("touch user"))?;
    tx.commit().await.map_err(|_| Fallback("db commit"))?;

    render_updated_course_json(&call, course.id, me).await
}

async fn render_updated_course_json(call: &Call, course_id: i64, me: i64) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let includes = vec!["hide_final_grades".to_string()];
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
                prefer_friendly_name: true,
            })
        })
        .await??;
    Ok(call.json(Value::Object(body)))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/courses` (`courses#create`)
// ============================================================================

async fn api_create_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = GlobalId::parse(&raw_account) else {
        return Err(Fallback("create course non-numeric account_id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account_id"));
    }
    let pool = call.ctx.app.db.default_pool();
    let chain = cdb::account_chain(pool, gid.0).await?;
    if chain.first().is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(gid.0), AccountId(call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_create = perm
        .ask(|p| {
            p.grants(
                &p.facts.accounts[&AccountId(gid.0)],
                Some(UserId(me)),
                "create_courses",
            )
        })
        .await?;
    if !can_create {
        // Check `mcc_specific_error_message` feature flag before returning 403
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        if flag_enabled(&call, ContextRef::Account(site_admin), "mcc_specific_error_message").await?
        {
            return Err(Fallback("mcc_specific_error_message check"));
        }
        return Ok(unauthorized(&call));
    }

    // Course creation runs callbacks (`copy_from_course_template`, `create_default_section`,
    // `course_account_associations`, `require_assignment_group`, `set_default_post_policy`, etc.)
    Err(Fallback("courses#create callbacks and template copy"))
}

// ============================================================================
// `DELETE /api/v1/courses/:id` (`courses#destroy`)
// ============================================================================

async fn api_destroy_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, strip_json(&raw_id), true).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let event = call.params.get("event").unwrap_or("");
    if event != "delete" && event != "conclude" {
        return Ok(bad_request_msg(
            &call,
            "Only \"delete\" and \"conclude\" events are allowed.",
        ));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let right = if event == "delete" {
        "delete"
    } else {
        "manage_courses_conclude"
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // Course delete/conclude triggers enrollment state updates, grading standard snapshotting,
    // blueprint/sis checks, and delayed jobs; hand off authorized mutations to Rails.
    Err(Fallback("courses#destroy state transition and callbacks"))
}

// ============================================================================
// `PUT /api/v1/accounts/:account_id/courses` (`courses#batch_update`)
// ============================================================================

async fn api_batch_update_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = GlobalId::parse(&raw_account) else {
        return Err(Fallback("batch_update non-numeric account_id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account_id"));
    }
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
    if course_ids.len() > 500 {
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

    // Map numeric course_ids[] matching Api.map_ids (dedup preserving order);
    // fall back on SIS/UUID/cross-shard identifiers.
    let mut mapped_ids: Vec<i64> = Vec::with_capacity(course_ids.len());
    for raw_cid in &course_ids {
        let trimmed = raw_cid.trim();
        if trimmed.contains(':') || trimmed.contains('~') {
            return Err(Fallback("batch_update sis or cross-shard course_id"));
        }
        if let Ok(n) = trimmed.parse::<i64>() {
            if n >= 0 && !mapped_ids.contains(&n) {
                mapped_ids.push(n);
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let mut conn = pool.acquire().await.map_err(|_| Fallback("db conn"))?;
    let mut prog = progress::create(&mut conn, "course_batch_update", "Account", gid.0, None, now)
        .await
        .map_err(|_| Fallback("progress create"))?;
    cdb::set_progress_completion(&mut conn, prog.id, 0.0)
        .await
        .map_err(|_| Fallback("progress completion"))?;
    prog.completion = Some(0.0);

    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("Course", "do_batch_update")
            .arg(RubyValue::ActiveRecord { class: "Progress".into(), id: prog.id })
            .arg(RubyValue::ActiveRecord { class: "User".into(), id: me })
            .arg(RubyValue::Array(mapped_ids.into_iter().map(RubyValue::Int).collect()))
            .arg(RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("event".into()),
                RubyValue::Str(ev.to_string()),
            )]))
            .arg(RubyValue::Symbol("api".into())),
    );
    let opts = RubyOptions {
        shard_id,
        ..RubyOptions::default()
    };
    let enqueued = ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|_| Fallback("batch_update job enqueue"))?;
    let job_id_str = enqueued.id().map(|id| id.to_string());
    cdb::set_progress_user_and_job(&mut conn, prog.id, me, job_id_str.as_deref(), now)
        .await
        .map_err(|_| Fallback("progress update"))?;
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

    Err(Fallback("Course#reset_content cloning and enrollment migration"))
}

// ============================================================================
// Event-only course state transitions (`offer` / `claim` / `conclude` / `delete` / `undelete`)
// ============================================================================

async fn handle_course_event_only(
    call: &Call,
    course: &canvas_db::courses_rows::CourseFull,
    me: i64,
    ev: &str,
    api_req: bool,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_chain = cdb::account_chain(pool, call.ctx.domain_root_account.id).await?;
    let domain_root_settings =
        Settings::parse(domain_chain.last().and_then(|a| a.settings.as_deref()));
    if domain_root_settings.truthy("require_confirmed_email")
        && !cdb::user_has_active_email(pool, me).await?
    {
        if api_req {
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
        return Err(Fallback("web course event unverified user redirect"));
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

    let norm_ev = if ev == "conclude" { "complete" } else { ev };
    let is_non_event = matches!(
        (norm_ev, course.workflow_state.as_str()),
        ("offer", "available")
            | ("claim", "claimed")
            | ("complete", "completed")
            | ("delete", "deleted")
    );
    if is_non_event {
        if api_req {
            return render_updated_course_json(call, course.id, me).await;
        }
        return Err(Fallback("web course non_event json/html"));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let source = if api_req { "api" } else { "manual" };

    match norm_ev {
        "claim" => {
            if cdb::course_has_graded_student_submissions(pool, course.id).await? {
                if api_req {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "workflow_state": [{
                                    "attribute": "workflow_state",
                                    "type": "Course cannot be unpublished if student submissions exist.",
                                    "message": "Course cannot be unpublished if student submissions exist."
                                }]
                            }
                        }),
                    )));
                }
                return Err(Fallback("web claim unpublishable flash"));
            }
            if course.workflow_state != "available" {
                return Err(Fallback("claim from non-available state"));
            }
            let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
            cdb::set_course_workflow_state(&mut tx, course.id, "claimed", now)
                .await
                .map_err(|_| Fallback("update workflow_state"))?;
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
                    event_type: "claimed",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(|_| Fallback("course audit insert"))?;
            if !inserted {
                let _ = tx.rollback().await;
                return Err(Fallback("auditor_course_records partition missing"));
            }
            tx.commit().await.map_err(|_| Fallback("db commit"))?;
            if api_req {
                return render_updated_course_json(call, course.id, me).await;
            }
            Err(Fallback("web course event response"))
        }
        "offer" => {
            if !matches!(course.workflow_state.as_str(), "created" | "claimed") {
                return Err(Fallback("offer from non-unpublished state"));
            }
            if cdb::course_has_active_or_invited_enrollments(pool, course.id).await? {
                return Err(Fallback("offer with invited enrollments notification"));
            }
            if !cdb::master_course_ids(pool, &[course.id]).await?.is_empty() {
                return Err(Fallback("offer blueprint course"));
            }
            let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
            cdb::set_course_workflow_state(&mut tx, course.id, "available", now)
                .await
                .map_err(|_| Fallback("update workflow_state"))?;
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
                    event_type: "published",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(|_| Fallback("course audit insert"))?;
            if !inserted {
                let _ = tx.rollback().await;
                return Err(Fallback("auditor_course_records partition missing"));
            }
            tx.commit().await.map_err(|_| Fallback("db commit"))?;
            if api_req {
                return render_updated_course_json(call, course.id, me).await;
            }
            Err(Fallback("web course event response"))
        }
        "undelete" => {
            if course.workflow_state != "deleted" {
                return Err(Fallback("undelete non-deleted course"));
            }
            let mut tx = pool.begin().await.map_err(|_| Fallback("db tx"))?;
            cdb::set_course_workflow_state(&mut tx, course.id, "claimed", now)
                .await
                .map_err(|_| Fallback("update workflow_state"))?;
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
                    event_type: "restored",
                    request_id: &req_id,
                    user_id: Some(me),
                    created_at: now,
                },
            )
            .await
            .map_err(|_| Fallback("course audit insert"))?;
            if !inserted {
                let _ = tx.rollback().await;
                return Err(Fallback("auditor_course_records partition missing"));
            }
            tx.commit().await.map_err(|_| Fallback("db commit"))?;
            if api_req {
                return render_updated_course_json(call, course.id, me).await;
            }
            Err(Fallback("web course event response"))
        }
        _ => Err(Fallback("course update state event")),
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
        if !matches!(method_override.as_deref(), Some("put" | "patch")) {
            return Err(Fallback("POST /courses/:id non-update _method"));
        }
    }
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

    // Fast path for `for_reload=true` (course settings reload form)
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
            return Err(Fallback("courses#update for_reload unauthorized HTML"));
        }
        if let Some(ct) = call.params.get("continue_to").filter(|s| !s.is_empty()) {
            let safe = (ct.starts_with('/') && !ct.starts_with("//"))
                || ct.starts_with(&call.origin);
            if !safe {
                return Err(Fallback("courses#update for_reload external continue_to"));
            }
        }
        let Some(cookie_key) = call.ctx.app.cookie_key.as_ref() else {
            return Err(Fallback("courses#update for_reload missing cookie_key"));
        };
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
            cookie_key,
            &headers,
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
                    "notice",
                    crate::routes::auth::session_cookie::SessionVal::Str(
                        b"Course was successfully updated.".to_vec(),
                        canvas_core::marshal::Encoding::Utf8,
                    ),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
        let target = call
            .params
            .get("continue_to")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}/courses/{}", call.origin, course.id));
        let mut res = crate::redirect::found(&target);
        res.headers_mut().append(header::SET_COOKIE, sess_cookie);
        return Ok(res);
    }

    Err(Fallback("courses#update web form submission"))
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
    if can_manage_links {
        // Check if tabs_json contains custom nav links; if not, handle cleanly
    }

    let raw_tabs = call
        .params
        .get("tabs_json")
        .ok_or(Fallback("update_nav missing tabs_json"))?;
    let parsed: Vec<Value> =
        serde_json::from_str(raw_tabs).map_err(|_| Fallback("update_nav invalid json"))?;
    let mut yaml_tabs: Vec<YamlVal> = Vec::new();
    for item in parsed {
        if item.is_null() {
            continue;
        }
        let Some(obj) = item.as_object() else {
            return Err(Fallback("update_nav non-object tab"));
        };
        if obj.get("type").and_then(Value::as_str) == Some("link") {
            return Err(Fallback("update_nav custom nav_menu_link"));
        }
        let Some(id_val) = obj.get("id") else {
            return Err(Fallback("update_nav missing tab id"));
        };
        let mut entry: Vec<(YamlVal, YamlVal)> = Vec::new();
        let yaml_id = if let Some(n) = id_val.as_i64() {
            YamlVal::Int(n)
        } else if let Some(s) = id_val.as_str() {
            if let Ok(n) = s.parse::<i64>() {
                YamlVal::Int(n)
            } else {
                YamlVal::Str(s.to_string())
            }
        } else {
            return Err(Fallback("update_nav complex tab id"));
        };
        entry.push((YamlVal::Str("id".into()), yaml_id));
        if obj.get("hidden").and_then(Value::as_bool) == Some(true) {
            entry.push((YamlVal::Str("hidden".into()), YamlVal::Bool(true)));
        }
        yaml_tabs.push(YamlVal::Hash(entry));
    }
    let encoded = yaml::encode(&YamlVal::Array(yaml_tabs));
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    cdb::update_course_tab_configuration(pool, course.id, &encoded, now)
        .await
        .map_err(|_| Fallback("update_course_tab_configuration"))?;

    if accept_json {
        Ok(call.json(json!({ "update_nav": true })))
    } else {
        Ok(crate::redirect::found(&format!(
            "{}/courses/{}/details",
            call.origin, course.id
        )))
    }
}
