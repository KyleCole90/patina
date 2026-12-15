//! `AssignmentsApiController#{show,create,update}`, `AssignmentsController#destroy`,
//! and `AssignmentExtensionsController#create`.

mod asset_processors;
mod migrated_urls;

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::Unported;
use canvas_serializers::assignment::{
    AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView,
};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{
    CwPerm, all_day_interpretation, encryption_key, has_str, jwt_encryption_key,
    param_to_bool, param_to_f64, param_to_i32, strip_json,
};
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::{AppState, Source};

pub async fn show(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, assignment, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        // the assignment JSON has no translated text: a course locale that
        // wins `infer_locale` answers as English, but for errors
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        crate::api::locale::localized(create_action(call, course, lang).await?, locale.as_deref()).await
    })
    .await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        crate::api::locale::localized(update_action(call, course, assignment, lang).await?, locale.as_deref()).await
    })
    .await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, course, assignment, lang)).await
}

pub async fn method_override(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let is_form = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        // Match `Rack::MethodOverride`: `_method` is read from form-encoded POST bodies
        // (or `X-Http-Method-Override` header), not from query strings on JSON POSTs.
        let method = if is_form {
            call.params
                .get("_method")
                .map(str::to_ascii_lowercase)
                .or(hdr_method)
        } else {
            hdr_method
        };
        match method.as_deref() {
            Some("put" | "patch") => update_action(call, course, assignment, lang).await,
            Some("delete") => destroy_action(call, course, assignment, lang).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

pub async fn create_extensions(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_extensions_action(call, course, assignment, lang)).await
}

async fn show_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    let params = &call.params;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    // `log_api_asset_access` writes `asset_user_accesses` on token requests.
    let token = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)));

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    let include_can_submit = has_str(&includes, "can_submit");
    if include_can_submit && !has_str(&includes, "submission") {
        includes.push("submission".into());
    }
    let include_submission = has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let needs_grading_by_section = params.boolean("needs_grading_count_by_section");
    let include_all_dates = params.boolean("all_dates");

    let mut sub_ids: Vec<i64> = Vec::new();
    if include_submission {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, &[asg_id], &sub_users).await?;
            for s in subs {
                sub_ids.push(s.id);
            }
        }
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        submissions: sub_ids.clone(),
        viewer: me,
        include_needs_grading: true,
        include_needs_grading_by_section: needs_grading_by_section,
        include_visibility: has_str(&includes, "assignment_visibility"),
        include_score_statistics: has_str(&includes, "score_statistics"),
        include_peer_review: has_str(&includes, "peer_review"),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    crate::user_content::prerender_assignments(&call, &mut rows, me).await;
    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(&call, d, me).await;
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let files = rows.discussion_files_scope(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(&call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    // Check `use_quiz_json?` and `context_module_action(:read)` before serializing.
    let result_type_quiz = params.get("result_type") == Some("Quiz");
    let in_module = store::assignment_in_any_context_module(pool, asg_id).await?;

    let outcome = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a_fact = p
                .facts
                .coursework
                .assignments
                .get(&asg_id)
                .ok_or(Unported("assignment policy fact missing"))?;
            if !p.grants(a_fact, me.map(UserId), "read") {
                return Ok(Err(()));
            }
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let a_row = &rows.assignments[&asg_id];
            if !av.assignment_visible_to_viewer_with_observed(a_row, me) {
                return Ok(Err(()));
            }

            if result_type_quiz
                && p.feature_enabled(AccountId(course.root_account_id), "newquizzes_on_quiz_page")
            {
                return Err(Unported("assignments_api show quiz_json"));
            }

            // `context_module_action(:read)` updates `context_module_progressions` for non-admin
            // users when the assignment is unlocked and belongs to a module.
            let is_admin = p.grants(c, me.map(UserId), "read_as_admin");
            let should_read_action = if in_module && !is_admin {
                let lock = av.assignment_lock_info(a_row)?;
                let blocked = lock.as_ref().is_some_and(|l| l.can_view == Some(false));
                !blocked
            } else {
                false
            };

            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let include_visibility =
                has_str(&includes, "assignment_visibility") && (can("read_as_admin") || can("manage_grades") || gran);
            let include_overrides = has_str(&includes, "overrides") && gran;

            let sub = if include_submission {
                if observed_users {
                    Some(AssignmentSubmission::Many(&sub_ids))
                } else {
                    sub_ids.first().copied().map(AssignmentSubmission::One)
                }
            } else {
                None
            };

            let aj = av.assignment_json(&AssignmentArgs {
                assignment: asg_id,
                include_discussion_topic: true,
                include_all_dates,
                override_dates,
                needs_grading_count_by_section: needs_grading_by_section,
                include_can_edit: has_str(&includes, "can_edit"),
                include_visibility,
                include_score_statistics: has_str(&includes, "score_statistics"),
                include_overrides,
                include_can_submit,
                include_webhook_info: has_str(&includes, "webhook_info"),
                include_ab_guid: has_str(&includes, "ab_guid"),
                include_checkpoints: has_str(&includes, "checkpoints"),
                include_peer_review: has_str(&includes, "peer_review"),
                submission: sub,
                submission_includes: &includes,
                ..AssignmentArgs::default()
            })?;
            Ok(Ok((Value::Object(aj), should_read_action)))
        })
        .await??;

    match outcome {
        Ok((body, should_read_action)) => {
            if should_read_action {
                if let Some(uid) = me {
                    let tags = crate::routes::modules::progression::assignment_all_tags(&rows, asg_id);
                    crate::routes::modules::progression::read_action(&call.ctx, course.id, uid, &tags).await?;
                }
            }
            if token {
                if let Some(uid) = me {
                    let a_row = rows.assignments.get(&asg_id);
                    let ag_code = a_row
                        .and_then(|a| a.assignment_group_id)
                        .map(|gid| format!("assignment_group_{gid}"))
                        .unwrap_or_else(|| "unknown".into());
                    let title = a_row.and_then(|a| a.title.as_deref());
                    let _ = canvas_db::courses_rows::log_course_asset_access(
                        pool,
                        uid,
                        course.id,
                        course.root_account_id,
                        &format!("assignment_{asg_id}"),
                        "assignments",
                        &ag_code,
                        None,
                        title,
                        now,
                    )
                    .await;
                }
            }
            Ok(call.json(body))
        }
        Err(()) => Ok(unauthorized(&call)),
    }
}

/// Serialize one newly created / updated / destroyed assignment with `assignment_json`.
async fn serialize_assignment(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    override_dates: bool,
    include_peer_review: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: me,
        include_needs_grading: true,
        include_peer_review,
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    crate::user_content::prerender_assignments(call, &mut rows, me).await;
    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(call, d, me).await;
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let files = rows.discussion_files_scope(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let val = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let aj = av.assignment_json(&AssignmentArgs {
                assignment: asg_id,
                include_discussion_topic: true,
                override_dates,
                include_peer_review,
                ..AssignmentArgs::default()
            })?;
            Ok::<Value, Unported>(Value::Object(aj))
        })
        .await??;
    Ok(val)
}

const ALLOWED_SUBMISSION_TYPES: &[&str] = &[
    "online_quiz",
    "none",
    "on_paper",
    "discussion_topic",
    "external_tool",
    "online_upload",
    "online_text_entry",
    "online_url",
    "media_recording",
    "not_graded",
    "wiki_page",
    "student_annotation",
    "ams",
    "",
];

const ALLOWED_GRADING_TYPES: &[&str] = &[
    "pass_fail",
    "percent",
    "letter_grade",
    "gpa_scale",
    "points",
    "not_graded",
];

fn parse_submission_types_param(param: Option<&Param>) -> Result<Option<Vec<String>>, Fallback> {
    let Some(p) = param else {
        return Ok(None);
    };
    let items: Vec<String> = match p {
        Param::List(list) => list
            .iter()
            .filter_map(Param::text)
            .map(|s| if s == "online_media_recording" { "media_recording".to_string() } else { s.to_string() })
            .collect(),
        Param::Str(s) => vec![if s == "online_media_recording" {
            "media_recording".to_string()
        } else {
            s.clone()
        }],
        Param::Null => return Ok(None),
        _ => return Ok(None),
    };
    Ok(Some(items))
}

/// `update_parameters_valid?` stops at the first failing check. Missing
/// annotation access returns false without adding a validation message.
async fn validate_assignment_input(
    call: &Call,
    pool: &canvas_db::PgPool,
    course: &canvas_db::serializer_rows::Course,
    ap: &indexmap::IndexMap<String, Param>,
    types: Option<&[String]>,
    unpublished: bool,
    api: bool,
) -> Result<Result<(Option<i64>, Option<AnnotatablePlan>), Value>, Fallback> {
    let group = ap
        .get("assignment_group_id")
        .and_then(Param::text)
        .filter(|s| !s.trim().is_empty())
        .map(crate::api::paginate::ruby_to_i);
    if group.is_some_and(|id| id <= 0) {
        let attr = "assignment[assignment_group_id]";
        let msg = "must be a positive number";
        return Ok(Err(
            json!({ "errors": { attr: [{ "attribute": attr, "type": msg, "message": msg }] } }),
        ));
    }
    let types = types.unwrap_or_default();
    if api {
        let keys = ["due_at", "lock_at", "unlock_at", "peer_reviews_assign_at"];
        if let Some(errors) = super::invalid_assignment_dates(|k| ap.get(k), &keys) {
            return Ok(Err(errors));
        }
        if types.iter().any(|s| s == "wiki_page") {
            let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            if !crate::page::env_helpers::course_inherited_bool(course.settings.as_deref(), &chain, "conditional_release", false) {
                // submission_types_valid? returns false inside the all? block.
                return Ok(Err(json!({ "errors": {} })));
            }
        }
        if types
            .iter()
            .any(|s| !ALLOWED_SUBMISSION_TYPES.contains(&s.as_str()) && !(unpublished && s == "default_external_tool"))
        {
            let attr = "assignment[submission_types]";
            let msg = "Invalid submission types";
            return Ok(Err(
                json!({ "errors": { attr: [{ "attribute": attr, "type": msg, "message": msg }] } }),
            ));
        }
    }
    let document = if types.iter().any(|s| s == "student_annotation") {
        let Some(plan) = plan_annotatable(call, pool, course, ap.get("annotatable_attachment_id")).await? else {
            return Ok(Err(json!({ "errors": {} })));
        };
        Some(plan)
    } else {
        None
    };
    Ok(Ok((group, document)))
}

fn is_blank_param(p: &Param) -> bool {
    match p {
        Param::Null => true,
        Param::Str(s) => s.trim().is_empty(),
        _ => false,
    }
}

fn is_empty_collection_param(p: &Param) -> bool {
    match p {
        Param::Null => true,
        Param::Str(s) => s.trim().is_empty(),
        Param::List(items) => items.is_empty(),
        Param::Hash(map) => map.is_empty(),
        _ => false,
    }
}

/// The nested ContentTag writer is update-only. Keep the existing content
/// unless the request rebinds it, even when the launch URL changes.
struct ToolTag {
    id: Option<i64>,
    handler: bool,
    content: Option<i64>,
    title: String,
    url: Option<String>,
    new_tab: Option<bool>,
    settings: Option<String>,
    data: Option<String>,
    write: bool,
    tool_13: Option<i64>,
}

impl ToolTag {
    async fn apply(&self, pool: &canvas_db::PgPool, assignment: i64, root: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
        if self.write {
            store::save_external_tag(pool, assignment, root, self.id, store::ExternalTag {
                content_type: if self.handler { "Lti::MessageHandler" } else { "ContextExternalTool" },
                content_id: self.content, title: &self.title, url: self.url.as_deref(), new_tab: self.new_tab,
                settings: self.settings.as_deref(), data: self.data.as_deref(),
            }, now).await?;
        }
        Ok(())
    }
}

async fn plan_tool_tag(
    call: &Call, course: i64, assignment: Option<i64>, attrs: Option<&Param>,
    quiz: Option<&store::QuizLtiToolRow>, external: bool,
) -> Result<Result<Option<ToolTag>, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let get = |k: &str| attrs.and_then(|a| a.get(k));
    if get("custom_params").is_some_and(|v| super::resource_links::custom_json(v).is_none()) {
        return Ok(Err(call.enc.render(StatusCode::BAD_REQUEST, json!({"errors": {
            "custom_params": [{"attribute": "custom_params", "type": "invalid",
                "message": "Invalid custom parameters. Please ensure they match the LTI 1.3 specification."}]
        }}))));
    }
    let existing = match assignment {
        Some(id) if external => store::assignment_tool_tag(pool, id).await?,
        _ => None,
    };
    if existing.is_none() && quiz.is_none() && !matches!(attrs, Some(Param::Hash(_))) {
        return Ok(Ok(None));
    }
    let (id, old_type, old_content, old_url, old_tab) = match existing {
        Some((id, ty, cid, u, tab, _)) => (Some(id), ty, cid, u, tab),
        None => (None, None, None, None, None),
    };
    let given = get("content_type").and_then(Param::text);
    let (explicit, handler) = match given {
        Some("ContextExternalTool" | "context_external_tool") => (true, false),
        Some("Lti::MessageHandler" | "lti/message_handler") => (true, true),
        _ => (false, old_type.as_deref() == Some("Lti::MessageHandler")),
    };
    let mut content = if explicit {
        Some(get("content_id").and_then(Param::text).and_then(|s| s.parse().ok()).unwrap_or(0))
    } else {
        old_content
    };
    let mut url = match get("url") {
        Some(v) => v.text().map(str::to_owned),
        None => old_url.clone(),
    };
    let handler = handler && quiz.is_none();
    if let Some(q) = quiz {
        content = Some(q.id);
        url = q.url.clone();
    }
    let mut title = "No title".to_string();
    let mut tool_13 = None;
    if handler {
        if let Some(cid) = content {
            if explicit && canvas_db::lti_rows::tool_proxy_guid_by_message_handler(pool, cid).await?.is_none() {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
        }
    } else {
        let mut tool = match content {
            Some(cid) => canvas_db::lti_rows::find_external_tool(pool, cid).await?,
            None => None,
        };
        if tool.is_none() && explicit {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        if tool.is_none() && url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
            let Some(c) = canvas_db::modules_rows::find_course(pool, course).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            let controls = context_feature_enabled(call, ContextRef::Account(c.root_account_id), "lti_registrations_next").await?;
            tool = crate::routes::lti::tool_finder::course_tag_tool(pool, &c, url.as_deref(), None, controls).await?;
        }
        if let Some(t) = tool {
            content = Some(t.id);
            title = t.name;
            tool_13 = (t.lti_version == "1.3").then_some(t.id);
        }
    }
    if !external {
        return Ok(Ok(None));
    }
    if let Some(raw) = &url {
        if get("url").is_some() && quiz.is_none() {
            url = crate::ruby_uri::validate_url_with_encoding(pool, raw).await?;
            if url.is_none() {
                return Ok(Err(call.enc.render(StatusCode::BAD_REQUEST, json!({"errors": {
                    "external_tool_tag": [{"attribute":"external_tool_tag","message":"is invalid","type":"invalid"}],
                    "external_tool_tag.url": [{"attribute":"external_tool_tag.url","message":"is not a valid URL","type":"is not a valid URL"}]
                }}))));
            }
        }
    }
    let data = match get("external_data") {
        Some(Param::Str(s)) if s.trim().is_empty() => Some(String::new()),
        Some(Param::Str(s)) => Some(serde_json::from_str::<Value>(s)
            .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?.to_string()),
        Some(v) => Some(v.to_json().to_string()),
        None => None,
    };
    let settings = get("link_settings").map(|v| v.to_json().to_string());
    let new_tab = get("new_tab").map(Param::ar_bool).unwrap_or(old_tab);
    let write = id.is_none() || (attrs.is_some() && (content != old_content || url != old_url || new_tab != old_tab
        || data.is_some() || settings.is_some() || handler != (old_type.as_deref() == Some("Lti::MessageHandler"))));
    Ok(Ok(Some(ToolTag { id, handler, content, title, url, new_tab, data, settings, write, tool_13 })))
}

/// On first binding to a 1.3 tool, the primary link shares the assignment's
/// LTI context UUID. Later rebindings preserve the old line item and results.
pub(crate) async fn create_primary_link(
    pool: &canvas_db::PgPool, assignment: i64, root: i64, tool: i64, context: &str,
    attrs: Option<&Param>, now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let get = |k: &str| attrs.and_then(|a| a.get(k));
    let present = |k: &str| get(k).and_then(Param::text).filter(|v| !v.trim().is_empty());
    let custom = get("custom_params").and_then(super::resource_links::custom_json).map(|v| v.to_string());
    let link = store::insert_lti_resource_link(
        pool, tool, root, assignment, &super::random_uuid_v4()?, context, present("url"), present("title"),
        custom.as_deref(), now,
    ).await?;
    let item = |k: &str| get("line_item").and_then(|v| v.get(k)).and_then(Param::text);
    store::create_coupled_line_item(pool, link, item("resourceId"), item("tag"), now).await?;
    Ok(())
}

pub(super) fn decode_secure_params_lti_id(token: &str) -> Result<Option<String>, Fallback> {
    let mut parts = token.split('.');
    let (Some(h_b64), Some(p_b64), Some(s_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Ok(None);
    };
    let Ok(header_bytes) = URL_SAFE_NO_PAD.decode(h_b64) else {
        return Ok(None);
    };
    let Ok(header) = serde_json::from_slice::<Value>(&header_bytes) else {
        return Ok(None);
    };
    if header.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Ok(None);
    }
    let Ok(sig_bytes) = URL_SAFE_NO_PAD.decode(s_b64) else {
        return Ok(None);
    };
    let jwt_key = jwt_encryption_key()?;
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(jwt_key.as_bytes()) else {
        return Ok(None);
    };
    mac.update(format!("{h_b64}.{p_b64}").as_bytes());
    if mac.verify_slice(&sig_bytes).is_err() {
        return Ok(None);
    }
    let Ok(payload_bytes) = URL_SAFE_NO_PAD.decode(p_b64) else {
        return Ok(None);
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&payload_bytes) else {
        return Ok(None);
    };
    let Some(lti_id) = payload
        .get("lti_assignment_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    Ok(Some(lti_id.to_string()))
}

async fn course_peer_review_enabled(call: &Call, course_id: i64) -> Result<bool, Fallback> {
    course_feature_enabled(call, course_id, "peer_review_allocation_and_grading").await
}

pub(crate) async fn course_feature_enabled(call: &Call, course_id: i64, flag: &str) -> Result<bool, Fallback> {
    context_feature_enabled(call, ContextRef::Course(course_id), flag).await
}

pub(crate) async fn context_feature_enabled(call: &Call, context: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::existing(&fenv, context)
        .await?;
    Ok(fenv.feature_enabled(&target, flag).await?)
}

/// `update_api_assignment`'s SIS attributes: with `manage_sis` on the course,
/// `sis_assignment_id` (blank is nil) and `integration_id` are assigned as
/// sent; without it both are dropped. `None` leaves the column as it is.
struct SisParams {
    sis_source_id: Option<Option<String>>,
    integration_id: Option<Option<String>>,
}

fn sis_params(ap: &indexmap::IndexMap<String, Param>, can_manage_sis: bool) -> Result<SisParams, Fallback> {
    let mut out = SisParams { sis_source_id: None, integration_id: None };
    if !can_manage_sis {
        return Ok(out);
    }
    // `params.permit` drops non-scalar values cleanly.
    let scalar = |v: &Param| -> Option<Option<String>> {
        match v {
            Param::Null => Some(None),
            Param::Str(t) | Param::Num(t) => Some(Some(t.clone())),
            _ => None,
        }
    };
    if let Some(v) = ap.get("sis_assignment_id").and_then(scalar) {
        out.sis_source_id = Some(v.filter(|t| !t.trim().is_empty()));
    }
    if let Some(v) = ap.get("integration_id").and_then(scalar) {
        out.integration_id = Some(v);
    }
    Ok(out)
}

/// `validates :sis_source_id, uniqueness: { scope: :root_account_id }`.
/// Returns `Ok(true)` if the `sis_source_id` is already taken on this root account.
async fn sis_source_id_taken(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    sis: &SisParams,
    existing: Option<(i64, Option<&str>)>,
) -> Result<bool, Fallback> {
    let Some(Some(id)) = &sis.sis_source_id else { return Ok(false) };
    if existing.is_some_and(|(_, cur)| cur == Some(id.as_str())) {
        return Ok(false);
    }
    Ok(store::assignment_sis_source_id_taken(pool, root_account_id, id, existing.map_or(0, |e| e.0)).await?)
}

fn param_to_yaml(v: &Param) -> canvas_core::yaml::Value {
    use canvas_core::yaml::Value as Y;
    match v {
        Param::Null => Y::Nil,
        Param::Bool(b) => Y::Bool(*b),
        Param::Str(s) => Y::Str(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                Y::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                Y::Float(f)
            } else {
                Y::Str(s.clone())
            }
        }
        Param::List(items) => Y::Array(items.iter().map(param_to_yaml).collect()),
        Param::Hash(map) => Y::HashWithIndifferentAccess(
            map.iter()
                .map(|(k, val)| (Y::Str(k.clone()), param_to_yaml(val)))
                .collect(),
        ),
    }
}

fn json_to_yaml(v: &Value) -> canvas_core::yaml::Value {
    use canvas_core::yaml::Value as Y;
    match v {
        Value::Null => Y::Nil,
        Value::Bool(b) => Y::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Y::Int(i)
            } else if let Some(f) = n.as_f64() {
                Y::Float(f)
            } else {
                Y::Str(n.to_string())
            }
        }
        Value::String(s) => Y::Str(s.clone()),
        Value::Array(items) => Y::Array(items.iter().map(json_to_yaml).collect()),
        Value::Object(map) => Y::Hash(
            map.iter()
                .map(|(k, val)| (Y::Str(k.clone()), json_to_yaml(val)))
                .collect(),
        ),
    }
}

/// Parse `assignment[integration_data]` (when `:manage_sis` is granted):
/// returns `Some(yaml_opt)` when the key was sent, `None` when omitted.
fn parse_integration_data(
    ap: &indexmap::IndexMap<String, Param>,
    can_manage_sis: bool,
) -> Result<Option<Option<String>>, Fallback> {
    if !can_manage_sis {
        return Ok(None);
    }
    let Some(v) = ap.get("integration_data") else {
        return Ok(None);
    };
    match v {
        Param::Null => Ok(Some(None)),
        Param::Hash(m) => {
            if m.is_empty() {
                Ok(Some(None))
            } else {
                let y = param_to_yaml(v);
                Ok(Some(Some(canvas_core::yaml::encode(&y))))
            }
        }
        Param::Str(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(Some(None));
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|_| Fallback::raised("JSON::ParserError", format!("unexpected token at '{trimmed}'")))?;
            match parsed {
                Value::Object(ref m) if m.is_empty() => Ok(Some(None)),
                Value::Object(_) => Ok(Some(Some(canvas_core::yaml::encode(&json_to_yaml(&parsed))))),
                other => {
                    let ruby_class = match other {
                        Value::Array(_) => "Array",
                        Value::String(_) => "String",
                        Value::Number(n) if n.is_i64() || n.is_u64() => "Integer",
                        Value::Number(_) => "Float",
                        Value::Bool(true) => "TrueClass",
                        Value::Bool(false) => "FalseClass",
                        Value::Null => "NilClass",
                        Value::Object(_) => "Hash",
                    };
                    Err(Fallback::raised(
                        "ActiveRecord::SerializationTypeMismatch",
                        format!("Attribute was supposed to be a Hash, but was a {ruby_class}. -- {trimmed}"),
                    ))
                }
            }
        }
        _ => Ok(Some(None)),
    }
}

/// Extract `assignment[ab_guid]` as `Option<Vec<String>>` (`Array(ab_guids).select(&:present?)`).
fn parse_ab_guid(ap: &indexmap::IndexMap<String, Param>) -> Option<Vec<String>> {
    let v = ap.get("ab_guid")?;
    let mut out = Vec::new();
    match v {
        Param::List(items) => {
            for item in items {
                if let Some(s) = item.text() {
                    if !s.trim().is_empty() {
                        out.push(s.to_string());
                    }
                }
            }
        }
        Param::Null => {}
        other => {
            if let Some(s) = other.text() {
                if !s.trim().is_empty() {
                    out.push(s.to_string());
                }
            }
        }
    }
    Some(out)
}

/// Compute `AssignmentUtil` SIS rules from the account chain.
pub(crate) async fn load_sis_account_rules(
    call: &Call,
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<(bool, Option<usize>), Fallback> {
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
    let sis_syncing = crate::page::env_helpers::account_inherited_bool(&chain, "sis_syncing", false);
    let new_sis_enabled = if sis_syncing {
        course_feature_enabled(call, course_id, "new_sis_integrations").await?
    } else {
        false
    };
    let sis_require_due_date = new_sis_enabled
        && crate::page::env_helpers::account_inherited_bool(&chain, "sis_require_assignment_due_date", false);
    let sis_name_len_req = new_sis_enabled
        && crate::page::env_helpers::account_inherited_bool(&chain, "sis_assignment_name_length", false);
    let sis_max_name_len: Option<usize> = if sis_name_len_req {
        let mut val = None;
        for a in chain.iter().rev() {
            if let Some(raw) = a.settings.as_deref() {
                if let Ok(y) = canvas_core::yaml::decode(raw) {
                    if let Some(entry) = y.get("sis_assignment_name_length_input") {
                        let inner = entry.get("value").unwrap_or(entry);
                        if let Some(i) = inner.as_i64() {
                            val = Some(i.max(0) as usize);
                            break;
                        } else if let Some(s) = inner.as_str() {
                            val = Some(crate::api::paginate::ruby_to_i128(s).max(0) as usize);
                            break;
                        }
                    }
                }
            }
        }
        Some(val.unwrap_or(0))
    } else {
        None
    };
    Ok((sis_require_due_date, sis_max_name_len))
}

/// Enqueue `assignment.delay_if_production.update_submissions` outside test mode.
pub(crate) async fn enqueue_update_submissions(
    pool: &canvas_db::PgPool,
    record_type: &str,
    asg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(record_type, asg_id, "update_submissions")
            .sender(canvas_jobs::ruby::Sender::Bypass),
    );
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// `AbstractAssignment#update_student_submissions(updating_user)`: inline in
/// test mode, a job otherwise.
async fn update_student_submissions(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    updating_user: Option<i64>,
    points_before: Option<f64>,
    ids: &[i64],
    recompute: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue};
        let user = updating_user.map_or(RubyValue::Nil, |id| RubyValue::ActiveRecord { class: "User".into(), id });
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record("Assignment", asg_id, "update_student_submissions").arg(user));
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let opts = RubyOptions { shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard), ..RubyOptions::default() };
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
        return Ok(());
    }
    let post_manually = store::assignment_post_manually(pool, course_id, asg_id).await?;
    let checkpoints = course_feature_enabled(call, course_id, "discussion_checkpoints").await?;
    let request_id = call.ctx.request_id();
    // the recompute's statistics read (on the secondary) sees the scores from
    // before the request, the pass/fail scores this loop rewrites included
    canvas_db::score_statistics::update(pool, course_id, now).await.map_err(Fallback::after_write)?;
    for id in ids {
        canvas_db::submissions_grading::regrade_for_assignment_change(
            pool, *id, updating_user, points_before, post_manually, checkpoints, &request_id, now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    if !recompute {
        return Ok(());
    }
    // `context.recompute_student_scores`, inside the save's transaction
    let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course_id).await.map_err(Fallback::after_write)?;
    let opts = canvas_db::grade_calculator::RecomputeOptions { score_statistics: false, ..Default::default() };
    canvas_db::grade_calculator::recompute_final_score(pool, &students, course_id, now, opts).await.map_err(Fallback::after_write)
}

/// A destroy whose grading rubric folded its points into the deleted save:
/// that save's `update_submissions_and_grades_if_details_changed` (graded
/// submissions regraded) and `update_submissions_later` (every submission saved).
/// Whether it regraded.
pub(crate) async fn points_changed_on_destroy(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    points_before: Option<f64>,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let regrade_ids = store::assignment_graded_submission_ids(pool, asg_id).await?;
    if !regrade_ids.is_empty() {
        // its `recompute_student_scores` runs inside the save's transaction and
        // reads (on the secondary) the scores from before the request: unchanged
        update_student_submissions(call, course_id, asg_id, None, points_before, &regrade_ids, false, now).await?;
    }
    if !call.ctx.app.test_mode {
        enqueue_update_submissions(pool, "Assignment", asg_id, now).await?;
        return Ok(!regrade_ids.is_empty());
    }
    let post_manually = store::assignment_post_manually(pool, course_id, asg_id).await?;
    let checkpoints = course_feature_enabled(call, course_id, "discussion_checkpoints").await?;
    for sid in store::assignment_submission_ids(pool, asg_id).await? {
        use canvas_db::submissions_grading::{resave_regraded_submission, resave_submission};
        if regrade_ids.contains(&sid) {
            resave_regraded_submission(pool, sid, post_manually, checkpoints, "MISSING", now).await
        } else {
            resave_submission(pool, sid, post_manually, checkpoints, "MISSING", now).await
        }
        .map_err(Fallback::after_write)?;
    }
    Ok(!regrade_ids.is_empty())
}

/// Only a root account with suppress_assignments permits this API field.
async fn suppression(pool: &canvas_db::PgPool, root_id: i64, param: Option<&Param>) -> Result<Option<bool>, Fallback> {
    let Some(p) = param else { return Ok(None) };
    let chain = canvas_db::page_env_store::account_chain_settings(pool, root_id).await?;
    Ok(crate::page::env_helpers::account_inherited_bool(&chain, "suppress_assignments", false).then(|| param_to_bool(p)))
}

/// update_from_params applies copy callbacks after the explicit publish
/// setting. Workflow events outside their source state are no-ops.
async fn copy_workflow(
    pool: &canvas_db::PgPool,
    rows: &AssignmentRows,
    id: i64,
    alignments: bool,
    ap: &indexmap::IndexMap<String, Param>,
    mut state: String,
) -> Result<String, Fallback> {
    let event = |key: &str| ap.get(key).map(param_to_bool);
    let duplicating = event("duplicated_successfully");
    let alignment = alignments.then(|| event("alignment_cloned_successfully")).flatten();
    if duplicating.is_some() || alignment.is_some() {
        let source = rows.assignments.get(&id).and_then(|a| a.duplicate_of_id);
        let finish = async |duplicate: bool| -> Result<String, Fallback> {
            let published = match source {
                Some(src) => adb::assignments(pool, &[src]).await?.first().is_some_and(|a| a.workflow_state == "published"),
                None => false,
            };
            let quiz = rows.assignments.get(&id).is_some_and(|a| a.submission_types.as_deref() == Some("external_tool"))
                && rows.external_tool_tags.get(&id).is_some_and(|t| t.content_type.as_deref() == Some("ContextExternalTool")
                    && t.content_id.is_some_and(|tid| rows.quiz_lti_tool_ids.contains(&tid)));
            let publish = !(duplicate && quiz) && (published || store::assignment_has_student_submissions(pool, id).await?);
            Ok(if publish { "published" } else { "unpublished" }.into())
        };
        if duplicating == Some(true) && matches!(state.as_str(), "duplicating" | "failed_to_duplicate") {
            if alignments {
                state = "outcome_alignment_cloning".into();
            } else {
                state = finish(true).await?;
            }
        } else if duplicating == Some(false) && state == "duplicating" {
            state = "failed_to_duplicate".into();
        }
        if alignment == Some(true) && matches!(state.as_str(), "outcome_alignment_cloning" | "failed_to_clone_outcome_alignment") {
            state = finish(false).await?;
        } else if alignment == Some(false) && state == "outcome_alignment_cloning" {
            state = "failed_to_clone_outcome_alignment".into();
        }
    }
    for (from, key, failure) in [
        ("migrating", "migrated_successfully", "failed_to_migrate"),
        ("importing", "cc_imported_successfully", "fail_to_import"),
    ] {
        if state == from {
            if let Some(success) = event(key) {
                state = if success { "unpublished" } else { failure }.into();
            }
        }
    }
    Ok(state)
}

/// turnitin_settings is shared by both plagiarism providers. API settings
/// are indifferent-access hashes, model defaults have symbol keys.
#[derive(Default)]
struct Plagiarism {
    turnitin: Option<bool>,
    vericite: Option<bool>,
    settings: Option<String>,
}

impl Plagiarism {
    async fn apply(&self, pool: &canvas_db::PgPool, id: i64) -> Result<(), canvas_db::Error> {
        if self.turnitin.is_some() || self.vericite.is_some() || self.settings.is_some() {
            canvas_db::assignments_submittable::set_plagiarism(pool, id, self.turnitin, self.vericite, self.settings.as_deref()).await?;
        }
        Ok(())
    }
}

fn report_settings(
    old: Option<&adb::Assignment>,
    turnitin: Option<&Param>,
    vericite: Option<&Param>,
    visibility: Option<&Param>,
) -> Result<Option<String>, Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    if turnitin.is_none() && vericite.is_none() && visibility.is_none() {
        return Ok(None);
    }
    for param in [turnitin, vericite].into_iter().flatten() {
        if !matches!(param, Param::Hash(_)) {
            return Err(Fallback::no_method_on("permit", param));
        }
    }
    let raw = old.and_then(|a| a.turnitin_settings.as_deref());
    let previous = raw.map(api::raised::yaml).transpose()?.unwrap_or(Y::Nil);
    let indifferent = vericite.or(turnitin).is_some() || matches!(previous, Y::HashWithIndifferentAccess(_));
    let mut settings = indexmap::IndexMap::<String, Y>::new();
    let ver = vericite.is_some() || old.is_some_and(|a| a.vericite_enabled);
    let flags: &[&str] = if ver {
        &["exclude_quoted", "exclude_self_plag", "store_in_index"]
    } else {
        &["s_paper_check", "internet_check", "journal_check", "exclude_biblio", "exclude_quoted", "submit_papers_to"]
    };
    let string = |s: &str| Y::Str(s.to_string());
    let key = "originality_report_visibility";
    if let Some(Param::Hash(input)) = vericite.or(turnitin) {
        for k in std::iter::once(key).chain(flags.iter().copied()) {
            if let Some(v) = input.get(k) {
                let val = if k == key { v.ruby_to_s() } else { u8::from(param_to_bool(v)).to_string() };
                settings.insert(k.into(), Y::Str(val));
            }
        }
        if !ver {
            let kind = match input.get("exclude_small_matches_type").and_then(Param::text) {
                Some("words") => "1", Some("percent") => "2", _ => "0",
            };
            let val = input.get("exclude_small_matches_value").and_then(Param::text)
                .map(crate::api::paginate::ruby_to_i).unwrap_or_default();
            let val = match kind {
                "1" => val.max(1).to_string(),
                "2" => (if (0..=100).contains(&val) { val } else { 0 }).to_string(),
                _ => String::new(),
            };
            settings.insert("exclude_type".into(), string(kind));
            settings.insert("exclude_value".into(), Y::Str(val));
        }
    } else {
        let values = canvas_serializers::assignment::turnitin_settings(raw, "immediate")?;
        for (k, value) in values {
            if k == key || flags.contains(&k.as_str()) || matches!(k.as_str(), "exclude_type" | "exclude_value" | "vericite" | "created") {
                settings.insert(k, match value {
                    Value::Bool(b) => Y::Bool(b),
                    Value::String(s) => Y::Str(s),
                    _ => Y::Str(value.to_string()),
                });
            }
        }
    }
    let report = visibility.and_then(Param::text).or_else(|| settings.get(key).and_then(Y::as_str));
    let report = match report {
        Some(s @ ("after_grading" | "after_due_date" | "never")) => s,
        _ => "immediate",
    };
    let view = if report == "never" { "0" } else { "1" };
    settings.insert(key.into(), string(report));
    if !ver {
        settings.insert("s_view_report".into(), string(view));
    }
    for k in flags {
        settings.entry((*k).to_string()).or_insert_with(|| string("0"));
    }
    for k in ["created", "error"] {
        if let Some(v) = previous.get(k).filter(|v| !matches!(v, Y::Nil | Y::Bool(false))) {
            settings.insert(k.into(), v.clone());
        }
    }
    let entries = settings.into_iter().map(|(k, v)| (if indifferent { Y::Str(k) } else { Y::Symbol(k) }, v)).collect();
    let encoded = yaml::encode(&if indifferent { Y::HashWithIndifferentAccess(entries) } else { Y::Hash(entries) });
    Ok((Some(encoded.as_str()) != raw).then_some(encoded))
}

async fn check_complex_assignment_params(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    ap: &indexmap::IndexMap<String, Param>,
    old: Option<&adb::Assignment>,
) -> Result<Plagiarism, Fallback> {
    // `update_new_quizzes_params` reads its two fields only for a new
    // quiz LTI assignment. Strong params discard them on other writes.
    // `update_assignment_attributes` discards both the switch and the
    // nested settings when the course doesn't have that integration.
    let pool = call.ctx.app.db.default_pool();
    let supplied = |key: &str| ap.get(key).is_some_and(|v| !matches!(v, Param::Null));
    let turnitin = if supplied("turnitin_enabled") || supplied("turnitin_settings") {
        let ids: Vec<_> = canvas_db::lti_rows::account_chain(pool, course.account_id)
            .await?
            .into_iter()
            .map(|account| account.id)
            .collect();
        let accounts = adb::accounts_turnitin_info(pool, &ids)
            .await?
            .into_iter()
            .map(|account| (account.id, account))
            .collect();
        canvas_serializers::assignment::account_chain_turnitin_enabled(&accounts, course.account_id)
    } else {
        false
    };
    let vericite = (supplied("vericite_enabled") || supplied("vericite_settings"))
        && canvas_db::gradebook_rows::plugin_setting_enabled(pool, "vericite").await?;
    let reports = Plagiarism {
        turnitin: ap.get("turnitin_enabled").filter(|_| turnitin).and_then(Param::ar_bool)
            .filter(|v| *v != old.is_some_and(|a| a.turnitin_enabled)),
        vericite: ap.get("vericite_enabled").filter(|_| vericite).and_then(Param::ar_bool)
            .filter(|v| *v != old.is_some_and(|a| a.vericite_enabled)),
        settings: report_settings(
            old, ap.get("turnitin_settings").filter(|_| turnitin),
            ap.get("vericite_settings").filter(|_| vericite), ap.get("report_visibility").filter(|v| !v.blank()),
        )?,
    };
    Ok(reports)
}

/// `update_api_assignment`'s `lti_resource_link_custom_params` (a key in
/// `external_tool_tag_attributes`: `custom_params.presence&.to_unsafe_h || {}`) and
/// `lti_resource_link_url` (`url.presence`), virtual attributes the version lists.
fn lti_resource_link_virtuals(ap: &indexmap::IndexMap<String, Param>) -> Vec<(&'static str, canvas_core::yaml::Value)> {
    use canvas_core::yaml::Value as Y;
    let Some(Param::Hash(t)) = ap.get("external_tool_tag_attributes") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(c) = t.get("custom_params") {
        let hash = match c {
            Param::Hash(h) => h.iter().map(|(k, v)| (Y::Str(k.clone()), param_to_yaml(v))).collect(),
            _ => Vec::new(),
        };
        out.push(("lti_resource_link_custom_params", Y::Hash(hash)));
    }
    for (key, attr) in [("url", "lti_resource_link_url"), ("title", "lti_resource_link_title")] {
        if let Some(v) = t.get(key).filter(|v| !v.blank()) {
            out.push((attr, param_to_yaml(v)));
        }
    }
    if let Some(line) = t.get("line_item") {
        for (key, attr) in [("resourceId", "line_item_resource_id"), ("tag", "line_item_tag")] {
            if let Some(v) = line.get(key) {
                out.push((attr, param_to_yaml(v)));
            }
        }
    }
    out
}

/// `update_lockdown_browser_settings`, when the raw params carry one of its keys
/// (strong params drop them; the check reads `assignment_params`): the new
/// `settings`, or `None` when they don't change.
fn lockdown_browser_settings(ap: &indexmap::IndexMap<String, Param>, settings: Option<&str>) -> Result<Option<Value>, Fallback> {
    const BOOLS: &[&str] = &["require_lockdown_browser", "require_lockdown_browser_for_results", "require_lockdown_browser_monitor"];
    const RAW: &[&str] = &["lockdown_browser_monitor_data", "access_code"];
    if !BOOLS.iter().chain(RAW).any(|k| ap.contains_key(*k)) {
        return Ok(None);
    }
    // settings is a jsonb column. Ruby indexes the stored hash before
    // assigning the symbol keys in update_lockdown_browser_settings.
    let old: Value = settings.map(serde_json::from_str).transpose()
        .map_err(api::raised::db_err)?.unwrap_or(Value::Null);
    let object = |v: &Value| match v {
        Value::Object(m) => Ok(m.clone()),
        Value::Null | Value::Bool(false) => Ok(serde_json::Map::new()),
        Value::Array(_) | Value::String(_) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
        _ => Err(Fallback::no_method_on("[]=", &Param::from_json(v.clone()))),
    };
    let mut new = object(&old)?;
    let mut ldb = object(&old["lockdown_browser"])?;
    for k in BOOLS {
        let Some(p) = ap.get(*k) else { continue };
        let value = match p {
            Param::List(_) | Param::Hash(_) => Value::Null,
            Param::Num(n) if n.contains(['.', 'e', 'E']) => Value::Null,
            _ => Value::Bool(param_to_bool(p)),
        };
        ldb.insert((*k).to_string(), value);
    }
    for k in RAW {
        if let Some(v) = ap.get(*k) {
            ldb.insert((*k).to_string(), v.to_json());
        }
    }
    new.insert("lockdown_browser".into(), Value::Object(ldb));
    let new = Value::Object(new);
    Ok((new != old).then_some(new))
}

/// A student annotation's source file, checked before the assignment writes anything
/// (`update_parameters_valid?`: it exists and the user can read it).
struct AnnotatablePlan {
    source: canvas_db::files_store::AttachmentRow,
    usage_rights_required: bool,
}

async fn plan_annotatable(
    call: &Call,
    pool: &canvas_db::PgPool,
    course: &canvas_db::serializer_rows::Course,
    v: Option<&Param>,
) -> Result<Option<AnnotatablePlan>, Fallback> {
    let Some(id) = v
        .and_then(Param::text)
        .map(crate::api::find::find_id)
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let Some(source) = canvas_db::files_store::attachment_by_id(pool, id).await? else {
        return Ok(None);
    };
    let gscope = GroupScope { courses: vec![CourseId(course.id)], users: vec![UserId(me)], ..GroupScope::default() };
    let files = canvas_policy::files_facts::FilesScope { attachments: vec![id], ..Default::default() };
    let mut perm = CwPerm::load_with_files(call, &gscope, &CourseworkScope::default(), Some(files)).await?;
    let readable = perm
        .ask(|p| p.facts.files.attachments.get(&id).is_some_and(|a| p.grants(a, Some(UserId(me)), "read")))
        .await?;
    if !readable {
        return Ok(None);
    }
    // `Course#usage_rights_required?`: a locked account value, else the course's, else the nearest account's
    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
    let mut account_val = false;
    let mut locked_val = None;
    for a in &chain {
        if let Some((val, locked)) = canvas_policy::facts::Settings::parse(a.settings.as_deref()).inheritable("usage_rights_required") {
            if locked {
                locked_val = Some(val);
                break;
            }
            account_val = val;
        }
    }
    let usage_rights_required = locked_val.unwrap_or_else(|| {
        canvas_policy::facts::Settings::parse(course.settings.as_deref())
            .inheritable("usage_rights_required")
            .map_or(account_val, |(val, _)| val)
    });
    Ok(Some(AnnotatablePlan { source, usage_rights_required }))
}

/// `attachment.copy_to_student_annotation_documents_folder(course)`: the file
/// itself when it's already there, else a copy (`copy_to_folder!`, renamed on a
/// duplicate name). Returns the attachment id the assignment takes.
async fn apply_annotatable(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    plan: &AnnotatablePlan,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let folder = canvas_db::files_store::get_or_create_unique_folder(
        pool,
        "Course",
        course.id,
        course.root_account_id,
        "student annotation documents",
        "Student Annotation Documents",
        now,
    )
    .await?;
    if plan.source.folder_id == Some(folder.id) {
        return Ok(plan.source.id);
    }
    let key = crate::routes::migrations::cc_create_key(&format!("attachment_{}", plan.source.id), "", false);
    let uuid = crate::file_store::generate_uuid();
    let copy_id = store::copy_attachment_to_course_folder(
        pool,
        plan.source.id,
        course.id,
        folder.id,
        course.root_account_id,
        plan.usage_rights_required,
        &key,
        &uuid,
        now,
    )
    .await?;
    store::set_annotation_copy_defaults(pool, copy_id).await?;
    let copy = canvas_db::files_store::attachment_by_id(pool, copy_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    crate::routes::files::ensure_media_object(&call.ctx, &copy).await?;
    crate::file_store::handle_duplicates(pool, &copy, "rename", None, now).await?;
    store::touch_course(pool, course.id, now).await?;
    Ok(copy_id)
}

/// Who runs `create_api_assignment`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CreateCaller<'a> {
    /// `POST /api/v1/courses/:course_id/assignments`
    #[default]
    Rest,
    /// `Mutations::CreateAssignment` from `CreateDiscussionTopic`: the caller
    /// creates the topic; its save syncs the message in and versions the result.
    ///
    /// `bare`: `DiscussionTopicsController`'s `@context.assignments.build` saved by
    /// the topic's sync save (no `points_possible` default, no submission recompute);
    /// the caller then runs `update_api_assignment`.
    Topic { description: Option<&'a str>, for_checkpoints: bool, bare: bool, deferred_refreshes: usize },
}

/// `create_api_assignment` for a new graded topic, with API-shaped params
/// (`assignment[submission_types]` is `["discussion_topic"]`).
pub(crate) async fn create_for_topic(call: Call, course_id: i64, description: Option<String>, for_checkpoints: bool, deferred_refreshes: usize) -> Outcome {
    let caller = CreateCaller::Topic { description: description.as_deref(), for_checkpoints, bare: false, deferred_refreshes };
    create_action_as(call, course_id.to_string(), None, caller).await
}

/// The bare assignment a REST topic save creates before `update_api_assignment`
/// (`apply_assignment_parameters`), with only the synced attributes in the params.
pub(crate) async fn create_bare_for_rest_topic(call: Call, course_id: i64, description: Option<String>) -> Outcome {
    let caller = CreateCaller::Topic { description: description.as_deref(), for_checkpoints: false, bare: true, deferred_refreshes: 2 };
    create_action_as(call, course_id.to_string(), None, caller).await
}

async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    create_action_as(call, raw_course, lang, CreateCaller::Rest).await
}

async fn create_action_as(call: Call, raw_course: String, lang: Option<String>, caller: CreateCaller<'_>) -> Outcome {
    // a course locale that wins `infer_locale` (`api::locale`); only the REST
    // create's caller falls back on its error answers
    let wins = matches!(caller, CreateCaller::Rest) && crate::api::locale::course_locale_wins_for(&call, &raw_course).await?;
    if !wins {
        english(&call, lang.as_deref()).await?;
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !wins {
        english_context(&call, &course).await?;
    }
    // `Course#require_assignment_group` names the group in `I18n.locale`
    let locale = if wins { course.locale.clone().unwrap_or_default() } else { "en".to_string() };
    let group_name = crate::i18n::t(&locale, "assignment_group.default_name", "Assignments", &[]);
    let default_asg_name = if locale == "en" { "Assignment".to_string() } else { group_name.clone() };

    let pool = call.ctx.app.db.default_pool();
    let cmeta = store::course_write_meta(pool, course.id).await?;
    // Non-UTC time zone changes `fancy_midnight` / `all_day` interpretation.

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    // `fancy_midnight`, `infer_all_day` and `time_zone_edited` read `Time.zone`
    let (zone, zone_name) = super::assignment_zone(&call).await?;

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_create, horizon_flag, can_set_scheme, can_manage_sis, account_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = p.grants(c, me.map(UserId), "manage_assignments_add");
            let hz = p.feature_enabled(AccountId(course.account_id), "horizon_course");
            let sis = p.grants(c, me.map(UserId), "manage_sis");
            let admin = me.is_some_and(|u| {
                crate::routes::speedgrader::common::course_account_membership_allows(p, c, UserId(u), None)
            });
            (can, hz, p.grants(c, me.map(UserId), "set_grading_scheme"), sis, admin)
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let peer_review_flag = course_peer_review_enabled(&call, course.id).await?;

    let ap = match call.params.require("assignment") {
        Ok(Param::Hash(h)) => h,
        Ok(_) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".to_string(),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    };

    // Validate submission_types early so `check_complex_assignment_params` knows if external_tool is used.
    let sub_types = parse_submission_types_param(ap.get("submission_types"))?;
    let sub_types_has_ext = sub_types
        .as_ref()
        .is_some_and(|st| st.iter().any(|s| s == "external_tool"));
    // `quiz_lti_assignment?` also recognizes a quiz tool by its launch URL.
    let url = ap
        .get("external_tool_tag_attributes")
        .and_then(|t| t.get("url"))
        .and_then(Param::text)
        .filter(|u| !u.trim().is_empty());
    let requested_quiz = ap.contains_key("quiz_lti");
    let quiz_tool = if requested_quiz || url.is_some() {
        let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
        let nearest_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
        store::course_quiz_lti_tool(pool, course.id, &nearest_first).await?
    } else {
        None
    };
    let quiz_lti = if !requested_quiz && quiz_tool.is_some() {
        let c = canvas_db::modules_rows::find_course(pool, course.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let controls = perm
            .ask(|p| p.feature_enabled(AccountId(c.root_account_id), "lti_registrations_next"))
            .await?;
        crate::routes::lti::tool_finder::course_tag_tool(pool, &c, url, None, controls)
            .await?
            .is_some_and(|t| t.tool_id.as_deref() == Some("Quizzes 2"))
    } else {
        requested_quiz
    };
    let sis = match caller {
        CreateCaller::Rest => Some(sis_params(ap, can_manage_sis)?),
        _ => None,
    };
    let new_integration_data = match caller {
        CreateCaller::Rest => parse_integration_data(ap, can_manage_sis)?.flatten(),
        _ => None,
    };
    let new_ab_guid = parse_ab_guid(ap);
    let reports = check_complex_assignment_params(&call, &course, ap, None).await?;
    let processors = match asset_processors::plan(
        &call, &course, None, sub_types.as_deref(), ap.get("asset_processors"),
    ).await? {
        Ok(plan) => plan,
        Err(response) => return Ok(response),
    };
    let sis_taken = match &sis {
        Some(sis) => sis_source_id_taken(pool, course.root_account_id, sis, None).await?,
        None => false,
    };
    let new_sis_source_id = sis.as_ref().and_then(|s| s.sis_source_id.clone().flatten());
    let new_integration_id = sis.as_ref().and_then(|s| s.integration_id.clone().flatten());

    let grading_periods = store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?;
    // The topic's initial association save bypasses create_api_assignment.
    if !matches!(caller, CreateCaller::Topic { bare: true, .. }) {
        if let Some(res) = super::grading_periods::allow_create(&call, course.id, ap, grading_periods, account_admin, &zone, now).await? {
            return Ok(res);
        }
    }
    let (requested_group_id, annotatable) = match validate_assignment_input(
        &call,
        pool,
        &course,
        ap,
        sub_types.as_deref(),
        true,
        matches!(caller, CreateCaller::Rest),
    )
    .await?
    {
        Ok(input) => input,
        Err(errors) => return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors)),
    };
    // `create_api_assignment` checks availability after validating the input,
    // but before the model validations run.
    let quiz_tool = quiz_tool.filter(|_| quiz_lti);
    if quiz_lti {
        if quiz_tool.is_none() || !course_feature_enabled(&call, course.id, "quizzes_next").await? {
            let attr = "external_tool_tag_attributes[url]";
            let msg = "New Quizzes is not enabled for this course";
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": { attr: [{ "attribute": attr, "message": msg, "type": msg }] }
                }),
            ));
        }
    }
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    // Account settings that enforce due_date / name_length.
    let (sis_require_due_date, sis_max_name_len) =
        load_sis_account_rules(&call, pool, course.id, course.account_id).await?;

    let tool_attrs = ap.get("external_tool_tag_attributes");
    let tool_tag = match plan_tool_tag(&call, course.id, None, tool_attrs, quiz_tool.as_ref(), sub_types_has_ext || quiz_lti).await? {
        Ok(t) => t,
        Err(response) => return Ok(response),
    };

    let grading_type = ap
        .get("grading_type")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or("points");
    let grading_type_invalid = !ALLOWED_GRADING_TYPES.contains(&grading_type);
    // `update_api_assignment`: `GradingStandard.for(context).where(id:).first`, only with
    // `:set_grading_scheme`; an unknown id leaves the standard unset.
    let grading_standard_id = match ap.get("grading_standard_id").filter(|v| !is_blank_param(v)) {
        Some(v) if can_set_scheme => {
            let id = v
                .text()
                .map(|s| crate::api::paginate::ruby_to_i128(s) as i64)
                .unwrap_or(0);
            if id <= 0 {
                None
            } else {
                let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
                let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
                match store::course_grading_standard_state(pool, course.id, &chain_ids, id).await?.as_deref() {
                    Some("active") => Some(id),
                    _ => None,
                }
            }
        }
        _ => None,
    };

    // `prepare_assignment_create_or_update` disables peer reviews on tool
    // assignments before deciding whether to create a peer review sub-assignment.
    let external = matches!(sub_types.as_deref(), Some([only]) if only == "external_tool");
    let peer_reviews = !external && ap.get("peer_reviews").is_some_and(param_to_bool);
    let automatic_peer_reviews = ap.get("automatic_peer_reviews").is_some_and(param_to_bool);
    let mut pr_parse_err: Option<super::peer_review_crud::PrPlanError> = None;
    let parsed_pr_params = if peer_reviews && peer_review_flag {
        match super::peer_review_crud::parse_peer_review_params(ap.get("peer_review")) {
            Ok(p) => Some(p),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
            Err(super::peer_review_crud::PrPlanError::Raised(cls, msg)) => {
                return Err(Fallback::raised(cls, msg));
            }
            Err(e) => {
                pr_parse_err = Some(e);
                None
            }
        }
    } else {
        None
    };

    let group_category_id: Option<i64> = match ap.get("group_category_id") {
        None | Some(Param::Null) => None,
        Some(p) => match p.text() {
            None | Some("") => None,
            Some(s) => match s.trim().parse::<i64>() {
                Ok(gid) if gid > 0 => {
                    if store::course_group_category_exists(pool, course.id, gid).await? {
                        Some(gid)
                    } else {
                        None
                    }
                }
                _ => None,
            },
        },
    };

    let mut submission_types_str = match &sub_types {
        _ if quiz_tool.is_some() => "external_tool".to_string(),
        Some(list) if !list.is_empty() => list.join(","),
        _ if grading_type == "not_graded" => "not_graded".to_string(),
        _ => "none".to_string(),
    };
    // `quiz_lti!` resets peer review settings after the sub-assignment decision.
    let mut peer_reviews = peer_reviews && !quiz_lti;
    let mut automatic_peer_reviews = automatic_peer_reviews && !quiz_lti;
    let mut group_category_id = group_category_id;
    // `convert_horizon_assignment` (before_validation)
    if horizon_flag {
        peer_reviews = false;
        automatic_peer_reviews = false;
        group_category_id = None;
        if !submission_types_str
            .split(',')
            .all(|s| matches!(s, "online_text_entry" | "online_upload" | "external_tool"))
        {
            submission_types_str = "online_text_entry".to_string();
        }
    }
    // update_submittable tests the entire column after convert_horizon_assignment.
    let classic_quiz = submission_types_str == "online_quiz";
    if submission_types_str == "wiki_page" {
        return Err(Fallback("assignment create linked wiki page"));
    }
    // `gradeable?`; `before_validation` clears points_possible for an ungradeable one
    let gradeable = !matches!(submission_types_str.as_str(), "not_graded" | "wiki_page");
    // `save!`'s validations; a failed create writes nothing
    let mut invalid = ModelErrors::default();
    invalid.annotation_group(&submission_types_str, group_category_id);
    if sis_taken {
        invalid.add(Check::SisSourceId, "has already been taken", Some("taken"));
    }

    // `anonymous_grading` (gated on `anonymous_marking` feature)
    let anonymous_grading = if ap.contains_key("anonymous_grading")
        && course_feature_enabled(&call, course.id, "anonymous_marking").await?
    {
        ap.get("anonymous_grading").is_some_and(param_to_bool)
    } else {
        false
    };
    if anonymous_grading && group_category_id.is_some() {
        invalid.add(Check::AnonymousBase, "Can't enable anonymous grading and group assignments together", None);
    }
    let anonymous_instructor_annotations = ap
        .get("anonymous_instructor_annotations")
        .is_some_and(param_to_bool);
    let freeze_on_copy = ap.get("freeze_on_copy").is_some_and(param_to_bool);
    let suppress_from_gradebook = suppression(pool, course.root_account_id, ap.get("suppress_assignment")).await?.unwrap_or(false);

    // `moderated_grading` on create
    let moderation_create: Option<super::moderation::Plan> = if ap.get("moderated_grading").is_some_and(param_to_bool) {
        let graded_for_mod = gradeable && grading_type != "not_graded";
        match super::moderation::plan(
            &call,
            course.id,
            ap,
            None,
            graded_for_mod,
            group_category_id.is_some(),
            peer_reviews,
        )
        .await
        {
            Ok(p) => Some(p),
            Err(super::moderation::PlanError::ApiValidation(body)) => {
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
            }
            Err(super::moderation::PlanError::ModelValidation(errs)) => {
                for (attr, _, kind, msg) in errs {
                    let check = match attr {
                        "moderated_grading" => Check::ModeratedGrading,
                        "grader_count" => Check::GraderCount,
                        "grader_section" => Check::GraderSection,
                        "final_grader" => Check::FinalGrader,
                        _ => Check::ModeratedGrading,
                    };
                    invalid.add(check, msg, Some(kind));
                }
                None
            }
            Err(super::moderation::PlanError::Fb(f)) => return Err(f),
        }
    } else {
        None
    };

    // Validate dates (ISO 8601).
    let parse_opt_date = |key: &str| -> Result<Option<chrono::NaiveDateTime>, Fallback> {
        match ap.get(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                Some(s) => Ok(super::parse_api_time(&zone, s, now)),
            },
        }
    };
    // `CanvasTime.fancy_midnight` at midnight in `Time.zone`, to the nanosecond
    // until the save; the columns keep microseconds
    let zoned_midnight = |d: chrono::NaiveDateTime| zone.local_to_utc(super::fancy_midnight_mem(zone.utc_to_local(d)));
    let due_mem = parse_opt_date("due_at")?.map(zoned_midnight);
    let unlock_mem = parse_opt_date("unlock_at")?;
    let lock_mem = parse_opt_date("lock_at")?.map(zoned_midnight);
    let due_at = due_mem.map(super::micros);
    let unlock_at = unlock_mem.map(super::micros);
    let lock_at = lock_mem.map(super::micros);
    let precise = precise_times(&[("due_at", due_mem), ("unlock_at", unlock_mem), ("lock_at", lock_mem)]);

    // `due_date_ok?` (skipped once the assignment has non-empty overrides)
    if due_outside_availability(due_at, unlock_at, lock_at) {
        let has_ov_param = ap.get("assignment_overrides").is_some_and(|v| !is_empty_collection_param(v));
        if !has_ov_param {
            invalid.add(Check::DueDate, "must be between availability dates", None);
        }
    }

    // Points possible: defaults to 0 on create when blank (a bare topic sync save
    // leaves it unset)
    let bare = matches!(caller, CreateCaller::Topic { bare: true, .. });
    let points_possible: Option<f64> = match ap.get("points_possible") {
        None | Some(Param::Null) if bare => None,
        None | Some(Param::Null) => Some(0.0),
        Some(p) => {
            if p.text().is_none_or(|s| s.trim().is_empty()) {
                Some(0.0)
            } else {
                let v = super::peer_review_crud::ruby_to_f64(p);
                if !v.is_finite() {
                    return Err(Fallback::raised("FloatDomainError", "NaN".to_string()));
                }
                Some(v)
            }
        }
    };

    let mut hide_in_gradebook = ap.get("hide_in_gradebook").is_some_and(param_to_bool);
    let mut omit_from_final_grade = ap.get("omit_from_final_grade").is_some_and(param_to_bool);
    let new_quizzes_settings = if quiz_tool.is_some() {
        let (nq, bad_nq_type) = super::web_actions::new_quizzes_settings(ap);
        if bad_nq_type {
            invalid.new_quizzes_type();
        }
        if let Some(t) = nq.get("type").and_then(Value::as_str) {
            hide_in_gradebook = t == "ungraded_survey";
            omit_from_final_grade = t == "ungraded_survey";
        }
        (!nq.is_empty()).then(|| json!({ "new_quizzes": nq }))
    } else {
        None
    };
    let ldb_settings = lockdown_browser_settings(ap, None)?;
    invalid.points(points_possible, None, gradeable);
    if grading_type_invalid {
        invalid.grading_type();
    }
    invalid.hide_in_gradebook(hide_in_gradebook, omit_from_final_grade, points_possible.filter(|_| gradeable));

    let allowed_attempts = match ap.get("allowed_attempts") {
        None | Some(Param::Null) => None,
        Some(p) if p.text().is_some_and(|s| s.trim().is_empty()) => None,
        Some(p) => match param_to_i32(p) {
            Some(-1) => None,
            Some(v) => {
                if v <= 0 {
                    invalid.allowed_attempts();
                }
                Some(v)
            }
            None => {
                invalid.allowed_attempts_not_a_number();
                None
            }
        },
    };

    let title = match ap.get("name") {
        None => "Unnamed Assignment",
        Some(Param::Null) => "",
        Some(p) => p.text().unwrap_or(""),
    };
    if title.trim().is_empty() {
        invalid.title_blank();
    }
    // `update_api_assignment`: without the param a new record takes the account's
    // `sis_default_grade_export` unless `Assignment.sis_grade_export_enabled?`;
    // `ensure_post_to_sis_valid` clears it for an ungradeable assignment
    let post_to_sis = match ap.get("post_to_sis") {
        Some(v) => param_to_bool(v),
        None => {
            let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let export_enabled = course_feature_enabled(&call, course.id, "post_grades").await?
                || store::has_post_grades_lti_tool(pool, course.id, &chain_ids).await?;
            !export_enabled && crate::page::env_helpers::account_inherited_bool(&chain, "sis_default_grade_export", false)
        }
    } && gradeable;
    // `assignment_name_length_ok?` and `due_date_required?`
    let max_name_len = if post_to_sis && grading_type != "not_graded" {
        sis_max_name_len.unwrap_or(255)
    } else {
        255
    };
    if title.chars().count() > max_name_len {
        invalid.title_too_long_max(max_name_len);
    }
    if sis_require_due_date
        && post_to_sis
        && grading_type != "not_graded"
        && due_at.is_none()
        && !ap.get("assignment_overrides").is_some_and(|v| !is_empty_collection_param(v))
    {
        invalid.add(Check::DueDate, "cannot be blank when Post to Sis is checked", None);
    }

    let allowed_extensions = match ap.get("allowed_extensions") {
        None | Some(Param::Null) => None,
        Some(Param::List(items)) => {
            let mut exts = Vec::with_capacity(items.len());
            for item in items {
                if let Some(s) = item.text() {
                    let clean = s.trim().trim_start_matches('.').to_ascii_lowercase();
                    exts.push(canvas_core::yaml::Value::Str(clean));
                }
            }
            if exts.is_empty() {
                None
            } else {
                let encoded = canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(exts));
                if encoded.len() > 255 {
                    invalid.allowed_extensions_too_long();
                }
                Some(encoded)
            }
        }
        Some(p) => match p.text() {
            Some(s) if !s.is_empty() => {
                let exts: Vec<canvas_core::yaml::Value> = s
                    .split(|c: char| c.is_ascii_whitespace() || c == ',')
                    .filter(|t| !t.is_empty())
                    .map(|t| canvas_core::yaml::Value::Str(t.trim().trim_start_matches('.').to_ascii_lowercase()))
                    .collect();
                if exts.is_empty() {
                    None
                } else {
                    let encoded = canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(exts));
                    if encoded.len() > 255 {
                        invalid.allowed_extensions_too_long();
                    }
                    Some(encoded)
                }
            }
            _ => None,
        },
    };

    if !invalid.is_empty() {
        // Rails copies the source during attribute assignment, before validation.
        if let Some(plan) = &annotatable {
            apply_annotatable(&call, &course, plan, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, invalid.render(false)));
    }

    let points_possible = if gradeable { points_possible } else { None };
    let effective_allowed_attempts = if matches!(submission_types_str.as_str(), "none" | "on_paper") {
        None
    } else {
        allowed_attempts
    };

    let published = ap.get("published").is_some_and(param_to_bool) && !horizon_flag;
    let workflow_state = if published { "published" } else { "unpublished" };
    // on a create only "Assignment Created" can broadcast; overrides notify 3 hours on
    let created_may_dispatch = store::assignment_created_may_dispatch(pool, &cmeta, published).await?;
    let explicit_position = ap.get("position").and_then(param_to_i32);
    // `infer_all_day` in `time_zone_edited`'s zone (`Time.zone` here)
    let (all_day, all_day_date) = all_day_interpretation(due_at.map(|d| zone.utc_to_local(d)), None, false, None);
    let muted = true;
    let lti_context_id = if let Some(sp) = ap.get("secure_params").and_then(Param::text).filter(|s| !s.is_empty()) {
        let Some(lti_id) = decode_secure_params_lti_id(sp)? else {
            return Ok(call.enc.render(
                StatusCode::UNAUTHORIZED,
                json!({ "errors": [{ "message": "An error occurred.", "error_code": "unauthorized" }] }),
            ));
        };
        if store::find_assignment_by_lti_context_id(pool, &lti_id).await?.is_some() {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "assignment[lti_context_id]": [{
                            "attribute": "assignment[lti_context_id]",
                            "message": "lti_context_id should be unique",
                            "type": "lti_context_id should be unique"
                        }]
                    }
                }),
            ));
        }
        lti_id
    } else {
        super::random_uuid_v4()?
    };
    let time_zone_edited = due_at.map(|_| zone_name.as_str());
    let description_owned = match (caller, ap.get("description").and_then(Param::text)) {
        (CreateCaller::Topic { description, .. }, _) => description.map(str::to_string),
        (CreateCaller::Rest, Some(d)) => Some(incoming_description(&call, d).await?),
        (CreateCaller::Rest, None) => None,
    };
    let description = description_owned.as_deref();
    let associations = plan_description_associations(&call, description, None, course.id, course.root_account_id).await?;
    let new_topic = if matches!(caller, CreateCaller::Rest) && submission_types_str == "discussion_topic" {
        Some(NewTopic::plan(&call, &course, description).await?)
    } else {
        None
    };
    check_description_renders(&call, description, course.id).await?;

    let peer_review_count = if horizon_flag || quiz_lti {
        0
    } else {
        ap.get("peer_review_count").and_then(param_to_i32).unwrap_or(0)
    };
    let peer_reviews_due_at = if quiz_lti {
        None
    } else {
        parse_opt_date("peer_reviews_assign_at")?
    };
    let intra_group_peer_reviews = !quiz_lti && ap.get("intra_group_peer_reviews").is_some_and(param_to_bool);
    let anonymous_peer_reviews = !quiz_lti && ap.get("anonymous_peer_reviews").is_some_and(param_to_bool);
    let pr_sub_req = ap.get("peer_review_submission_required").map(|v| match v {
        Param::Null => true,
        _ => param_to_bool(v),
    });
    let pr_across_sec = ap.get("peer_review_across_sections").map(|v| match v {
        Param::Null => false,
        _ => param_to_bool(v),
    });

    // Validate & plan `assignment_overrides` BEFORE inserting the assignment.
    let mut topic_batch_error = None;
    let ov_plan = if let Some(ov_param) = ap.get("assignment_overrides") {
        if is_empty_collection_param(ov_param) {
            None
        } else {
            let uid = me.expect("require_user");
            let synthetic = store::AssignmentWriteMeta {
                id: 0,
                context_id: course.id,
                root_account_id: Some(course.root_account_id),
                title: Some(title.to_string()),
                description: description.map(str::to_string),
                assignment_group_id: requested_group_id,
                points_possible,
                grading_type: Some(grading_type.to_string()),
                grading_standard_id,
                submission_types: Some(submission_types_str.clone()),
                workflow_state: workflow_state.to_string(),
                position: explicit_position,
                due_at,
                unlock_at,
                lock_at,
                all_day,
                all_day_date,
                only_visible_to_overrides: ap.get("only_visible_to_overrides").is_some_and(param_to_bool),
                omit_from_final_grade,
                hide_in_gradebook,
                post_to_sis,
                peer_reviews,
                automatic_peer_reviews,
                peer_review_count: Some(peer_review_count),
                peer_reviews_due_at,
                peer_reviews_assigned: false,
                intra_group_peer_reviews,
                anonymous_peer_reviews,
                peer_review_submission_required: pr_sub_req.unwrap_or(true),
                peer_review_across_sections: pr_across_sec.unwrap_or(true),
                group_category_id,
                grade_group_students_individually: ap.get("grade_group_students_individually").is_some_and(param_to_bool),
                moderated_grading: false,
                anonymous_grading: false,
                grader_count: Some(0),
                final_grader_id: None,
                grader_section_id: None,
                grader_comments_visible_to_graders: true,
                graders_anonymous_to_graders: false,
                grader_names_visible_to_final_grader: true,
                allowed_attempts: effective_allowed_attempts,
                allowed_extensions: allowed_extensions.clone(),
                important_dates: ap.get("important_dates").is_some_and(param_to_bool),
                sis_source_id: None,
                integration_id: None,
                integration_data: None,
                annotatable_attachment_id: None,
                has_sub_assignments: false,
                version_number: Some(0),
                muted,
                created_at: Some(now),
                migration_id: None,
            };
            match super::overrides::try_prepare_sync_assignment_overrides(
                pool,
                course.id,
                &synthetic,
                group_category_id,
                peer_review_flag,
                Some(ov_param),
                &mut perm,
                uid,
                &super::overrides::ZoneNow::of(&call.ctx).await?,
            )
            .await?
            {
                Ok(plan) => Some(plan),
                Err(err_json) => {
                    let body = super::overrides::invalid_record_errors_from_override_json(&err_json);
                    if matches!(caller, CreateCaller::Rest) {
                        return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
                    }
                    // The nested mutation returns the batch error after the
                    // parent and its discussion have been saved.
                    topic_batch_error = Some(body);
                    None
                }
            }
        }
    } else {
        None
    };

    // Validate & plan `PeerReviewSubAssignment` + `peer_review_overrides` BEFORE any DB write.
    let pr_plan = if let Some(err) = pr_parse_err {
        match err {
            super::peer_review_crud::PrPlanError::Invalid(msg) => {
                let m = format!("Peer Review: {msg}");
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } }),
                ));
            }
            super::peer_review_crud::PrPlanError::ModelInvalid(_) => {
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": {} })));
            }
            super::peer_review_crud::PrPlanError::NotFound => return Ok(call.error(ApiError::NotFound)),
            super::peer_review_crud::PrPlanError::Raised(cls, msg) => return Err(Fallback::raised(cls, msg)),
            super::peer_review_crud::PrPlanError::Db(f) => return Err(f),
        }
    } else if let Some(ref pr_parsed) = parsed_pr_params {
        let parent_ovs_after = match ov_plan {
            Some(ref p) => p.planned_parent_overrides(pool).await?,
            None => vec![],
        };
        match super::peer_review_crud::plan_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentSnapshotForPr {
                course_id: course.id,
                account_id: course.account_id,
                submission_types: &submission_types_str,
                group_category_id,
                due_at,
                unlock_at,
                lock_at,
            },
            None,
            pr_parsed,
            &parent_ovs_after,
        )
        .await
        {
            Ok(p) => Some(p),
            Err(super::peer_review_crud::PrPlanError::Invalid(msg)) => {
                let m = format!("Peer Review: {msg}");
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "base": [{ "attribute": Value::Null, "message": m, "type": m }] } }),
                ));
            }
            Err(super::peer_review_crud::PrPlanError::ModelInvalid(_)) => {
                return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": {} })));
            }
            Err(super::peer_review_crud::PrPlanError::NotFound) => return Ok(call.error(ApiError::NotFound)),
            Err(super::peer_review_crud::PrPlanError::Raised(cls, msg)) => return Err(Fallback::raised(cls, msg)),
            Err(super::peer_review_crud::PrPlanError::Db(f)) => return Err(f),
        }
    } else {
        None
    };

    let created_broadcast = created_may_dispatch
        && !matches!(caller, CreateCaller::Topic { for_checkpoints: true, .. })
        && preflight_note(pool, &course, crate::notifications::AssignmentNote::Created, now).await?;
    let create_deprioritize_nonactive = if has_students && call.ctx.app.test_mode {
        let gscope = GroupScope { courses: vec![CourseId(course.id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(&call, &gscope, &CourseworkScope::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    let group = if let Some(gid) = requested_group_id {
        match store::find_active_assignment_group(pool, course.id, gid).await? {
            Some(g) => g,
            None => {
                store::ensure_default_assignment_group_named(pool, course.id, Some(course.root_account_id), now, &group_name, &default_asg_name)
                    .await?
            }
        }
    } else {
        store::ensure_default_assignment_group_named(pool, course.id, Some(course.root_account_id), now, &group_name, &default_asg_name)
            .await?
    };
    let group_id = group.id;
    let default_title_owned: String;
    let title = if ap.contains_key("name") {
        title
    } else {
        default_title_owned = group
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(super::singularize_en)
            .unwrap_or_else(|| "Assignment".to_string());
        &default_title_owned
    };
    let position = match explicit_position {
        Some(p) => p,
        // `acts_as_list scope: :assignment_group` on the base class: every row in the group
        None => canvas_db::assignments_submittable::acts_as_list_bottom(pool, group_id).await? + 1,
    };
    let new_id = store::create_assignment(
        pool,
        &store::NewAssignmentRow {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            assignment_group_id: group_id,
            title,
            description,
            position,
            points_possible,
            grading_type,
            grading_standard_id,
            submission_types: &submission_types_str,
            workflow_state,
            due_at,
            unlock_at,
            lock_at,
            all_day,
            all_day_date,
            only_visible_to_overrides: ap.get("only_visible_to_overrides").is_some_and(param_to_bool),
            omit_from_final_grade,
            hide_in_gradebook,
            post_to_sis,
            peer_reviews,
            automatic_peer_reviews,
            peer_review_count,
            peer_reviews_due_at,
            intra_group_peer_reviews,
            anonymous_peer_reviews,
            group_category_id,
            grade_group_students_individually: ap
                .get("grade_group_students_individually")
                .is_some_and(param_to_bool),
            allowed_attempts: effective_allowed_attempts,
            allowed_extensions: allowed_extensions.as_deref(),
            important_dates: ap.get("important_dates").is_some_and(param_to_bool),
            sis_source_id: new_sis_source_id.as_deref(),
            integration_id: new_integration_id.as_deref(),
            integration_data: new_integration_data.as_deref(),
            lti_context_id: &lti_context_id,
            time_zone_edited,
            muted,
            now,
        },
    )
    .await?;
    if let Some(ref guids) = new_ab_guid {
        store::set_assignment_ab_guid(pool, new_id, guids).await?;
    }
    reports.apply(pool, new_id).await?;
    if let Some(plan) = processors {
        plan.apply(&call, new_id).await.map_err(Fallback::after_write)?;
    }
    if anonymous_grading || anonymous_instructor_annotations || freeze_on_copy || suppress_from_gradebook {
        store::set_assignment_extra_flags(
            pool,
            new_id,
            anonymous_grading.then_some(true),
            anonymous_instructor_annotations.then_some(true),
            freeze_on_copy.then_some(true),
            suppress_from_gradebook.then_some(true),
            None,
            None,
            None,
        )
        .await?;
    }
    if let Some(ref m) = moderation_create {
        super::moderation::apply_columns(pool, new_id, m).await?;
    }
    if horizon_flag {
        if let Some(Param::Hash(ed)) = ap.get("estimated_duration_attributes") {
            let secs = ed.get("duration").and_then(Param::text).and_then(|s| s.parse::<i64>().ok());
            store::upsert_estimated_duration(pool, new_id, secs, course.root_account_id, now).await?;
        }
    }
    associations.apply(&crate::user_content::Req::from(&call), new_id).await?;
    if let Some(plan) = &annotatable {
        let att = apply_annotatable(&call, &course, plan, now).await.map_err(crate::api::Fallback::after_write)?;
        store::set_assignment_annotatable_attachment(pool, new_id, att).await?;
        crate::routes::files::render_annotation(&call, att).await.map_err(Fallback::after_write)?;
    }
    if let Some(gs) = grading_standard_id {
        store::save_grading_standard_usage(pool, gs, now).await?;
    }
    // `update_cached_due_dates?` holds for a new record: `mark_module_progressions_outdated`
    store::mark_course_progressions_outdated(pool, course.id).await?;
    if quiz_tool.is_some() {
        store::update_assignment_peer_review_flags(pool, new_id, Some(false), Some(false)).await?;
    }
    if let Some(tag) = tool_tag {
        tag.apply(pool, new_id, course.root_account_id, now).await?;
        if let Some(tool) = tag.tool_13 {
            create_primary_link(pool, new_id, course.root_account_id, tool, &lti_context_id, tool_attrs, now)
                .await.map_err(Fallback::after_write)?;
        }
    }
    // ContentTag runs SLM before the assignment's update_submissions_later.
    if quiz_tool.is_some() && has_students {
        quiz_tag_recompute(&call, course.id, course.root_account_id, new_id, create_deprioritize_nonactive, now).await?;
        if call.ctx.app.test_mode && points_possible.is_some() {
            let manual = store::assignment_post_manually(pool, course.id, new_id).await?;
            for sid in store::assignment_submission_ids(pool, new_id).await? {
                canvas_db::submissions_grading::resave_submission(pool, sid, manual, false, "MISSING", now)
                    .await.map_err(Fallback::after_write)?;
            }
        }
    }
    // `update_from_params`' lockdown browser keys land in the same hash
    let settings = match (new_quizzes_settings.as_ref(), ldb_settings) {
        (Some(nq), Some(Value::Object(ldb))) => {
            let mut m = nq.as_object().cloned().unwrap_or_default();
            m.extend(ldb);
            Some(Value::Object(m))
        }
        (nq, ldb) => nq.cloned().or(ldb),
    };
    if let Some(ref v) = settings {
        store::set_assignment_settings(pool, new_id, &v.to_string()).await?;
    }

    if !quiz_lti {
        store::update_assignment_peer_review_flags(pool, new_id, pr_sub_req, pr_across_sec).await?;
    }

    if let Some(ref plan) = ov_plan {
        super::overrides::apply_sync_assignment_overrides(
            pool,
            course.root_account_id,
            new_id,
            0,
            Some(course.root_account_id),
            plan,
            now,
        )
        .await?;
    }

    let mut slm_ids = vec![new_id];
    if let Some(ref pr_p) = pr_plan {
        let applied = super::peer_review_crud::apply_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentRowForPrSync {
                id: new_id,
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_group_id: Some(group_id),
                title,
                description,
                workflow_state,
                omit_from_final_grade,
                peer_reviews,
                automatic_peer_reviews,
                peer_review_count: Some(peer_review_count),
                peer_reviews_due_at,
                peer_reviews_assigned: false,
                intra_group_peer_reviews,
                anonymous_peer_reviews,
                peer_review_submission_required: pr_sub_req.unwrap_or(true),
                peer_review_across_sections: pr_across_sec.unwrap_or(true),
                group_category_id,
            },
            pr_p,
            now,
        )
        .await?;
        let sub_id = applied.pr_sub_id;
        if applied.created {
            store::create_default_post_policy(pool, course.id, sub_id, course.root_account_id, now).await?;
            let sub_attrs = av::load_attrs(pool, sub_id).await.map_err(crate::api::Fallback::after_write)?;
            let mut tx = pool.begin().await?;
            av::insert_version(&mut tx, sub_id, &sub_attrs.new_record_version_yaml(), now).await?;
            tx.commit().await?;
            if workflow_state == "published" && cmeta.workflow_state == "available" {
                if let Some(d) = applied.due_at.filter(|d| *d > now) {
                    canvas_db::checkpoint_writes::insert_due_date_smart_alert(
                        pool,
                        "PeerReviewSubAssignment",
                        sub_id,
                        d,
                        course.root_account_id,
                        now,
                    )
                    .await?;
                }
            }
        }
        slm_ids.push(sub_id);
    }

    // `CreateAssignment` with `for_checkpoints`: `has_sub_assignments = true`
    if matches!(caller, CreateCaller::Topic { for_checkpoints: true, .. }) {
        store::set_has_sub_assignments(pool, new_id).await?;
    }
    let mut virtuals = lti_resource_link_virtuals(ap);
    virtuals.extend(precise);
    let version_zone = (!zone.is_utc()).then_some(&zone);
    write_created_assignment(pool, caller, new_id, version_zone, &virtuals, now).await.map_err(Fallback::after_write)?;
    if classic_quiz {
        save_new_quiz(
            pool,
            &canvas_db::assignments_submittable::NewQuiz {
                published,
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_id: new_id,
                title,
                description,
                due_at,
                unlock_at,
                lock_at,
                points_possible,
                assignment_group_id: Some(group_id),
                now,
            },
            ov_plan.is_some(),
        ).await.map_err(Fallback::after_write)?;
    }
    write_created_overrides(pool, new_id, version_zone, now).await.map_err(Fallback::after_write)?;
    if let Some(topic) = new_topic {
        topic.save(&call, &course, new_id, title, description, published, now).await.map_err(Fallback::after_write)?;
    }
    // `create_default_post_policy` (or manual post policy + audit event for anonymous/moderated)
    if anonymous_grading || moderation_create.is_some() {
        super::moderation::apply_audit_and_policy(pool, course.id, new_id, me, None, now)
            .await
            .map_err(Fallback::after_write)?;
    } else {
        store::create_default_post_policy(pool, course.id, new_id, course.root_account_id, now).await?;
    }
    // `update_due_date_smart_alerts` (a new record's `update_cached_due_dates?` holds)
    if published && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await? {
        canvas_db::quizzes_store::sync_due_date_smart_alert(pool, new_id, due_at, now).await?;
    }
    // `workflow_change_refresh_content_partication_counts`: the column default is
    // "published"; from a topic, its sync save publishes and both saves see it
    let refreshes = match caller {
        CreateCaller::Rest => usize::from(!published) + usize::from(submission_types_str == "not_graded"),
        // A delayed topic can schedule its own job between these saves.
        CreateCaller::Topic { deferred_refreshes, .. } => if published { 2 - deferred_refreshes } else { 0 },
    };
    super::refresh_participation_counts(pool, course.id, refreshes, now).await?;
    // `broadcast_notifications` after the save commits, before `SubmissionLifecycleManager.recompute`
    if created_broadcast {
        let msg = crate::notifications::AssignmentMsg {
            course_id: course.id,
            assignment_id: new_id,
            title: title.to_string(),
            due_at,
        };
        send_note(&call, course.root_account_id, crate::notifications::AssignmentNote::Created, &msg, create_deprioritize_nonactive)
            .await.map_err(Fallback::after_write)?;
    }

    if let Some(mut body) = topic_batch_error {
        body["id"] = json!(new_id);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
    }
    if bare {
        // the topic's sync save doesn't recompute submissions
    } else if has_students && call.ctx.app.test_mode {
        // `delay_if_production` runs inline in test mode. The REST create runs
        // `SubmissionLifecycleManager.recompute(assignment, update_grades:
        // calc_grades, executing_user: user)` for the assignment and its peer
        // review sub assignment; a topic's assignment, its `after_save` recompute.
        let rest = matches!(caller, CreateCaller::Rest);
        let calc_grades = !rest || call.params.value("calculate_grades").is_none_or(super::param_to_bool);
        for aid in &slm_ids {
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id: course.id,
                    root_account_id: course.root_account_id,
                    assignment_ids: std::slice::from_ref(aid),
                    update_grades: calc_grades,
                    deprioritize_nonactive: create_deprioritize_nonactive,
                    checkpoints: false,
                    executing_user: if rest { me } else { None },
                    late_policy: !rest,
                },
                now,
            )
            .await?;
            if rest {
                canvas_db::submissions_grading::late_policy_after_assignment_create(
                    pool,
                    course.id,
                    *aid,
                    &call.ctx.request_id(),
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
        }
    } else if has_students {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            slm_ids,
            false,
            me,
            "rust:assignments_api#create",
            now,
        )
        .await?;
    }

    schedule_auto_peer_review(&call, course.id, new_id, now).await?;
    let mut body = serialize_assignment(&call, course.id, new_id, true, peer_review_flag).await.map_err(Fallback::after_write)?;
    // before_create sets muted on the instance. Auto-posting a missing
    // grade changes the database row without reloading that instance.
    if matches!(caller, CreateCaller::Rest) {
        body["muted"] = json!(muted);
    }
    if classic_quiz {
        render_new_quiz(&mut body);
    }
    if grading_periods && !account_admin {
        // `assignment_editable_fields_valid?` asked `in_closed_grading_period?`
        // before the save made any submissions, and the answer is memoized
        if let Some(obj) = body.as_object_mut().filter(|o| o.contains_key("in_closed_grading_period")) {
            obj.insert("in_closed_grading_period".into(), json!(false));
        }
    }
    Ok(call.enc.render(StatusCode::CREATED, body))
}

/// Who runs `update_api_assignment`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum UpdateCaller<'a> {
    /// `PUT /api/v1/courses/:course_id/assignments/:id`
    #[default]
    Rest,
    /// `Mutations::UpdateAssignment` from `UpdateDiscussionTopic`: the topic's
    /// early save syncs its title and message into the assignment first.
    /// `checkpointed`: the parent of discussion checkpoints, which the
    /// caller updates itself (`DiscussionCheckpointUpdaterService`).
    ///
    /// `publish`: the `publish!` save after a REST create (`publish_later`), whose
    /// sync is versioned like any save (`only_visible_to_overrides`, `due_at` first).
    ///
    /// `group_category`: the topic's group set after its early save, for
    /// `effective_group_category_id` (`group_category_id || discussion_topic&.group_category_id`).
    Topic { topic_id: i64, description: Option<&'a str>, rest: bool, checkpointed: bool, publish: bool, group_category: Option<i64>, override_batch: bool, early_save: bool },
}

/// `update_api_assignment` for a graded topic's assignment, with the params
/// already shaped like the API's (`assignment[...]`).
pub(crate) async fn update_for_topic(
    call: Call,
    course_id: i64,
    asg_id: i64,
    topic_id: i64,
    description: Option<String>,
    checkpointed: bool,
    group_category: Option<i64>,
    early_save: bool,
) -> Outcome {
    let override_batch = call.params.value("assignment").is_some_and(|a| a.get("assignment_overrides").is_some());
    let caller = UpdateCaller::Topic {
        topic_id, description: description.as_deref(), rest: false, checkpointed, publish: false, group_category, override_batch, early_save,
    };
    update_action_as(call, course_id.to_string(), asg_id.to_string(), None, caller, UpdateEntry::Nested).await
}

/// `update_for_topic` from `DiscussionTopicsController#update`'s
/// `apply_assignment_parameters`: the topic saved first, so the sync writes its
/// version and `update_api_assignment` versions only what it changes beyond that.
pub(crate) async fn update_for_rest_topic(
    call: Call,
    course_id: i64,
    asg_id: i64,
    topic_id: i64,
    description: Option<String>,
) -> Outcome {
    let caller = UpdateCaller::Topic { topic_id, description: description.as_deref(), rest: true, checkpointed: false, publish: false, group_category: None, override_batch: false, early_save: true };
    update_action_as(call, course_id.to_string(), asg_id.to_string(), None, caller, UpdateEntry::Nested).await
}

/// The `publish!` that follows a REST create's `apply_assignment_parameters`
/// (`publish_later`): its sync publishes the assignment in one plain save.
pub(crate) async fn publish_for_rest_topic(
    call: Call,
    course_id: i64,
    asg_id: i64,
    topic_id: i64,
    description: Option<String>,
) -> Outcome {
    let caller = UpdateCaller::Topic { topic_id, description: description.as_deref(), rest: true, checkpointed: false, publish: true, group_category: None, override_batch: false, early_save: true };
    update_action_as(call, course_id.to_string(), asg_id.to_string(), None, caller, UpdateEntry::Nested).await
}

/// `@event.update(due_at:)` from `PUT /api/v1/calendar_events/assignment_:id`:
/// the API update path with `call.params` holding `assignment[due_at]`.
/// Which entry point runs [`update_action_as`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateEntry {
    /// `assignments_api#update`, whose `track_update_metrics` reads `hide_in_gradebook`
    Api,
    /// a caller that shaped the API params itself (discussion topics)
    Nested,
    /// `calendar_events_api#update`'s `@event.update(due_at:)`
    Calendar,
}

pub(crate) async fn update_for_calendar(call: Call, course_id: i64, asg_id: i64) -> Outcome {
    update_action_as(call, course_id.to_string(), asg_id.to_string(), None, UpdateCaller::Rest, UpdateEntry::Calendar).await
}

async fn update_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    update_action_as(call, raw_course, raw_asg, lang, UpdateCaller::Rest, UpdateEntry::Api).await
}

async fn update_action_as(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
    caller: UpdateCaller<'_>,
    entry: UpdateEntry,
) -> Outcome {
    let api_update = entry == UpdateEntry::Api;
    let wins = matches!(caller, UpdateCaller::Rest) && crate::api::locale::course_locale_wins_for(&call, &raw_course).await?;
    if !wins {
        english(&call, lang.as_deref()).await?;
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !wins {
        english_context(&call, &course).await?;
    }

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let cmeta = store::course_write_meta(pool, course.id).await?;

    let Some(existing) = store::assignment_meta(pool, course.id, asg_id, entry == UpdateEntry::Calendar).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    // `fancy_midnight`, `infer_all_day` and `time_zone_edited` read `Time.zone`
    let (zone, zone_name) = super::assignment_zone(&call).await?;

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let (can_update, can_grade, can_set_scheme) = perm
        .ask(|p| {
            let a_fact = &p.facts.coursework.assignments[&asg_id];
            let upd = p.grants(a_fact, me.map(UserId), "update");
            let grd = p.grants(a_fact, me.map(UserId), "grade");
            (upd, grd, p.grants(a_fact, me.map(UserId), "set_grading_scheme"))
        })
        .await?;

    // `params.require(:assignment)` raises after both permission checks;
    // a string or array crashes `needs_grading_permission?`'s `dig` first
    if let Some(p @ (Param::Str(_) | Param::List(_))) = call.params.value("assignment") {
        let cls = match p {
            Param::Str(_) => "String",
            _ => "Array",
        };
        return Err(Fallback::raised("TypeError", format!("{cls} does not have #dig method")));
    }
    let ap = match call.params.require("assignment") {
        Ok(Param::Hash(h)) => Some(h),
        Ok(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'dig' for {}", crate::api::raised::receiver(other)),
            ));
        }
        Err(_) => None,
    };

    // `needs_grading_permission?` check runs before `authorized_action(..., :update)`.
    let changing_grade_attr = ap.is_some_and(|ap| {
        (ap.contains_key("points_possible") && ap.get("points_possible").and_then(param_to_f64) != existing.points_possible)
            || (ap.contains_key("grading_type")
                && ap.get("grading_type").and_then(Param::text) != existing.grading_type.as_deref())
            || (ap.contains_key("grading_standard_id")
                && ap.get("grading_standard_id").and_then(Param::text).and_then(|s| s.parse::<i64>().ok())
                    != existing.grading_standard_id)
    });
    if changing_grade_attr && store::assignment_has_graded_submissions(pool, asg_id).await? && !can_grade {
        return Ok(unauthorized(&call));
    }
    if !can_update {
        return Ok(unauthorized(&call));
    }
    let Some(ap) = ap else {
        return Ok(call.error(ApiError::param_missing("assignment")));
    };

    let peer_review_flag = course_peer_review_enabled(&call, course.id).await?;

    // Complex existing state or complex incoming params -> fallback to Rails.
    let parsed_sub_types = parse_submission_types_param(ap.get("submission_types"))?;
    let moderation_on = matches!(caller, UpdateCaller::Rest) && super::moderation::enabling(ap, &existing);
    let can_manage_sis = if matches!(caller, UpdateCaller::Rest) {
        perm.ask(|p| p.facts.courses.get(&CourseId(course.id)).map(|c| p.grants(c, me.map(UserId), "manage_sis")))
            .await?
            .unwrap_or(false)
    } else {
        false
    };
    let sis = if matches!(caller, UpdateCaller::Rest) {
        Some(sis_params(ap, can_manage_sis)?)
    } else {
        None
    };
    let parsed_integration_data = if matches!(caller, UpdateCaller::Rest) {
        parse_integration_data(ap, can_manage_sis)?
    } else {
        None
    };
    let new_integration_data: Option<String> = match parsed_integration_data {
        Some(v) => v,
        None => existing.integration_data.clone(),
    };
    let new_ab_guid = parse_ab_guid(ap);
    let reports = check_complex_assignment_params(&call, &course, ap, rows.assignments.get(&asg_id)).await?;
    let processors = match asset_processors::plan(
        &call, &course, existing.submission_types.as_deref(), parsed_sub_types.as_deref(), ap.get("asset_processors"),
    ).await? {
        Ok(plan) => plan,
        Err(response) => return Ok(response),
    };
    let sis_taken = match &sis {
        Some(sis) => sis_source_id_taken(pool, course.root_account_id, sis, Some((asg_id, existing.sis_source_id.as_deref()))).await?,
        None => false,
    };
    let new_sis_source_id = match sis.as_ref().and_then(|s| s.sis_source_id.clone()) {
        Some(v) => v,
        None => existing.sis_source_id.clone(),
    };
    let new_integration_id = match sis.as_ref().and_then(|s| s.integration_id.clone()) {
        Some(v) => v,
        None => existing.integration_id.clone(),
    };
    if existing.has_sub_assignments && !matches!(caller, UpdateCaller::Topic { checkpointed: true, .. } | UpdateCaller::Rest) {
        return Err(Fallback("assignment update checkpointed topic without checkpoints"));
    }
    // a linked quiz or topic saves itself from the assignment (`update_submittable`)
    let linked = match (caller, existing.submission_types.as_deref()) {
        (UpdateCaller::Rest, Some(st))
            if parsed_sub_types.as_ref().is_none_or(|v| v.len() == 1 && v[0] == st) =>
        {
            super::submittable::Linked::find(pool, asg_id, st).await?
        }
        _ => None,
    };
    // a checkpointed parent from the API: only its topic and checkpoints, unsynced
    let rest_checkpointed = matches!(caller, UpdateCaller::Rest) && existing.has_sub_assignments
        && (entry != UpdateEntry::Calendar || linked.is_some());
    if rest_checkpointed && !matches!(linked, Some(super::submittable::Linked::Topic(_))) {
        return Err(Fallback("assignment update complex existing assignment"));
    }
    let other_submittables = match (caller, &linked) {
        (UpdateCaller::Rest, Some(l)) => l.has_other_links(pool, asg_id, rest_checkpointed).await?,
        // the tool tag is checked with the external tool attributes below
        // A due-date edit may target a parent with checkpoints even
        // when there is no associated discussion topic.
        (UpdateCaller::Rest, None) if entry == UpdateEntry::Calendar && existing.has_sub_assignments => {
            store::assignment_has_submittables_besides(pool, asg_id, 0, true).await?
        }
        (UpdateCaller::Rest, None) => store::assignment_has_submittables(pool, asg_id).await?,
        (UpdateCaller::Topic { topic_id, checkpointed, .. }, _) => {
            store::assignment_has_submittables_besides(pool, asg_id, topic_id, checkpointed).await?
        }
    };
    if other_submittables {
        return Err(Fallback("assignment update linked submittable or module tag"));
    }
    // `grading_periods_allow_submittable_update?`: `update_api_assignment`'s first check
    let grading_periods = store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await?;
    // `constrained_by_grading_periods?`
    let mut gp_constrained = false;
    // Plain model saves do not call the API's grading period checks.
    if grading_periods && entry != UpdateEntry::Calendar && !matches!(caller, UpdateCaller::Topic { publish: true, .. }) {
        let admin = perm
            .ask(|p| {
                p.facts.courses.get(&CourseId(course.id)).is_some_and(|c| {
                    me.is_some_and(|u| {
                        crate::routes::speedgrader::common::course_account_membership_allows(p, c, UserId(u), None)
                    })
                })
            })
            .await?;
        let was = super::grading_periods::Was {
            submission_types: existing.submission_types.as_deref(),
            due_at: existing.due_at,
            only_visible_to_overrides: existing.only_visible_to_overrides,
        };
        if let Some(res) = super::grading_periods::allow_update(
            &call,
            course.id,
            super::grading_periods::UpdateParams {
                only_visible_to_overrides: ap.get("only_visible_to_overrides"),
                due_at: ap.contains_key("due_at").then(|| ap.get("due_at")),
            },
            &was,
            true,
            admin,
            &zone,
            now,
        ).await? {
            return Ok(res);
        }
        gp_constrained = !admin;
    }
    let (requested_group_id, annotatable) = match validate_assignment_input(
        &call,
        pool,
        &course,
        ap,
        parsed_sub_types.as_deref(),
        existing.workflow_state == "unpublished",
        api_update,
    )
    .await?
    {
        Ok(input) => input,
        Err(errors) => return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors)),
    };
    // Only an explicit change of submission types clears the document.
    let kept_document = existing
        .annotatable_attachment_id
        .filter(|_| parsed_sub_types.is_none());
    // planned with the new values, before the save
    // Topic callbacks handle their own broadcasts. Check only the three
    // Assignment broadcast policies when saving through SubmittableHelper.
    let notifications_exist = if matches!(caller, UpdateCaller::Topic { rest: true, .. }) {
        canvas_db::graphql_wave7::has_any_notification(pool, &[
            "Assignment Created", "Assignment Changed", "Assignment Due Date Changed",
        ]).await?
    } else {
        store::any_notifications_exist(pool).await?
    };
    let freezer_raw = if store::assignment_is_frozen_copy(pool, asg_id).await? {
        match store::assignment_freezer_settings(pool).await? {
            Some(raw) => {
                let can_manage_frozen = perm
                    .ask(|p| {
                        p.facts
                            .courses
                            .get(&CourseId(course.id))
                            .is_some_and(|c| p.grants(c, me.map(UserId), "manage_frozen_assignments"))
                    })
                    .await?;
                if can_manage_frozen { None } else { Some(raw) }
            }
            None => None,
        }
    } else {
        None
    };

    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    let has_subs = store::assignment_has_any_submissions(pool, asg_id).await?;
    let (_, sis_max_name_len) = load_sis_account_rules(&call, pool, course.id, course.account_id).await?;

    // `save!`'s validations, rendered before the first write
    let mut invalid = ModelErrors::default();
    if sis_taken {
        invalid.add(Check::SisSourceId, "has already been taken", Some("taken"));
    }
    let new_title: String = if let Some(p) = ap.get("name") {
        let s = match p {
            Param::Null => "",
            _ => p.text().unwrap_or(""),
        };
        if s.trim().is_empty() && existing.title.as_deref() != Some(s) {
            invalid.title_blank();
        }
        s.to_string()
    } else {
        existing.title.clone().unwrap_or_else(|| "Assignment".into())
    };

    let new_description: Option<String> = if let UpdateCaller::Topic { description, .. } = caller {
        // `update_assignment`'s `description = message`
        description.map(str::to_string)
    } else if ap.contains_key("description") {
        match ap.get("description").and_then(Param::text) {
            Some(d) => Some(incoming_description(&call, d).await?),
            None => None,
        }
    } else {
        existing.description.clone()
    };

    let new_points: Option<f64> = if let Some(p) = ap.get("points_possible") {
        if p.text().is_none_or(|s| s.trim().is_empty()) {
            Some(0.0)
        } else {
            let v = super::peer_review_crud::ruby_to_f64(p);
            if !v.is_finite() {
                return Err(Fallback::raised("FloatDomainError", "NaN".to_string()));
            }
            Some(v)
        }
    } else {
        existing.points_possible
    };
    // `process_if_quiz`
    let new_points = linked.as_ref().and_then(|l| l.quiz_points()).unwrap_or(new_points);

    let new_grading_type: String = if let Some(p) = ap.get("grading_type") {
        let gt = p.text().unwrap_or("points");
        if !ALLOWED_GRADING_TYPES.contains(&gt) {
            invalid.grading_type();
        }
        gt.to_string()
    } else {
        existing.grading_type.clone().unwrap_or_else(|| "points".into())
    };
    // `update_api_assignment`: with `:set_grading_scheme`, a blank id clears the standard and
    // an id `GradingStandard.for(context)` finds sets it; an unknown id changes nothing.
    let new_grading_standard_id = match ap.get("grading_standard_id") {
        Some(v) if can_set_scheme => {
            if is_blank_param(v) {
                None
            } else {
                let id = v
                    .text()
                    .map(|s| crate::api::paginate::ruby_to_i128(s) as i64)
                    .unwrap_or(0);
                if id <= 0 {
                    existing.grading_standard_id
                } else {
                    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
                    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
                    match store::course_grading_standard_state(pool, course.id, &chain_ids, id).await?.as_deref() {
                        Some("active") => Some(id),
                        _ => existing.grading_standard_id,
                    }
                }
            }
        }
        _ => existing.grading_standard_id,
    };
    // `needs_to_update_submissions?`: `update_student_submissions` regrades graded
    // submissions when the points, grading type or standard change
    let regrade_ids = if new_grading_standard_id != existing.grading_standard_id
        || new_points != existing.points_possible
        || new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
    {
        store::assignment_graded_submission_ids(pool, asg_id).await?
    } else {
        Vec::new()
    };
    let regrade = !regrade_ids.is_empty();

    // `update_api_assignment` skips the key when `group_category_deleted_with_submissions?`
    let existing_gc_deleted = match existing.group_category_id {
        Some(gc) => store::group_category_name_deleted(pool, gc).await?.is_some_and(|(_, deleted)| deleted),
        None => false,
    };
    let skip_gc_update = existing_gc_deleted && store::assignment_has_submitted_submissions(pool, asg_id).await?;
    let new_group_category_id: Option<i64> = if ap.contains_key("group_category_id") && !skip_gc_update {
        let parsed_gc = match ap.get("group_category_id") {
            None | Some(Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => match s.trim().parse::<i64>() {
                    Ok(gid) if gid > 0 => {
                        if store::course_group_category_exists(pool, course.id, gid).await? {
                            Some(gid)
                        } else {
                            None
                        }
                    }
                    _ => None,
                },
            },
        };
        // `group_category_changes_ok?`: not once students have submitted
        if parsed_gc != existing.group_category_id && store::assignment_has_submitted_submissions(pool, asg_id).await? {
            // `save!` raises RecordInvalid: the API adds `invalid_record` to the model errors
            let msg = "The group category can't be changed because students have already submitted on this assignment";
            let invalid = format!("Validation failed: Group category {msg}");
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": {
                    "group_category_id": [{ "attribute": "group_category_id", "message": msg, "type": msg }],
                    "invalid_record": [{ "attribute": "invalid_record", "message": invalid, "type": invalid }],
                } }),
            ));
        }
        parsed_gc
    } else {
        existing.group_category_id
    };
    let new_grade_group_indiv = ap
        .get("grade_group_students_individually")
        .map(param_to_bool)
        .unwrap_or(existing.grade_group_students_individually);

    let new_sub_types: String = if let Some(st) = parsed_sub_types {
        if st.as_slice() == ["wiki_page"] {
            return Err(Fallback("assignment update linked wiki page"));
        }
        st.join(",")
    } else {
        existing.submission_types.clone().unwrap_or_else(|| "none".into())
    };

    invalid.annotation_group(&new_sub_types, new_group_category_id);
    let new_workflow_state: String = if let Some(p) = ap.get("published") {
        if param_to_bool(p) {
            "published".into()
        } else {
            // `DraftStateValidations#validate_draft_state_change` + `Assignment#unpublish_ok?`
            if existing.workflow_state != "unpublished" {
                let has_subs = store::assignment_has_student_submissions(pool, asg_id).await?;
                if has_subs {
                    invalid.add(
                        Check::Unpublish,
                        "Can't unpublish if there are student submissions",
                        None,
                    );
                }
                if has_subs || store::assignment_subs_have_student_submissions(pool, asg_id).await? {
                    invalid.add(
                        Check::Unpublish,
                        "Can't unpublish if there are student submissions for the assignment or its sub_assignments",
                        None,
                    );
                }
            }
            "unpublished".into()
        }
    } else {
        existing.workflow_state.clone()
    };
    let alignments = (ap.contains_key("duplicated_successfully") || ap.contains_key("alignment_cloned_successfully"))
        && perm.ask(|p| p.feature_enabled(AccountId(course.root_account_id), "course_copy_alignments")).await?;
    let start_clone = alignments && ap.get("duplicated_successfully").is_some_and(param_to_bool)
        && matches!(new_workflow_state.as_str(), "duplicating" | "failed_to_duplicate");
    let mut new_workflow_state = copy_workflow(pool, &rows, asg_id, alignments, ap, new_workflow_state).await?;

    let parse_opt_date_update = |key: &str, cur: Option<chrono::NaiveDateTime>| -> Result<Option<chrono::NaiveDateTime>, Fallback> {
        if !ap.contains_key(key) {
            return Ok(cur);
        }
        match ap.get(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                // the calendar's `@event.update(due_at:)` casts the attribute:
                // `Time.zone.parse`, nil where it finds no date or raises
                Some(s) if entry == UpdateEntry::Calendar => Ok(crate::time_parse::ar_cast(&zone, s, now)),
                Some(s) => Ok(super::parse_api_time(&zone, s, now)),
            },
        }
    };
    let assigned = |mem, cur, fancy| assigned_date(&zone, mem, cur, fancy);
    // `infer_times` runs in `update_api_assignment`, not in the calendar's plain `update`
    let infer = entry != UpdateEntry::Calendar;
    let due_mem = assigned(parse_opt_date_update("due_at", existing.due_at)?, existing.due_at, infer);
    let unlock_mem = assigned(parse_opt_date_update("unlock_at", existing.unlock_at)?, existing.unlock_at, false);
    let lock_mem = assigned(parse_opt_date_update("lock_at", existing.lock_at)?, existing.lock_at, infer);
    let new_due = due_mem.map(super::micros);
    let new_unlock = unlock_mem.map(super::micros);
    let new_lock = lock_mem.map(super::micros);
    let precise = precise_times(&[("due_at", due_mem), ("unlock_at", unlock_mem), ("lock_at", lock_mem)]);

    // `due_date_ok?` (skipped once the assignment has overrides); `save!` raises,
    // and the API adds `invalid_record`
    if due_outside_availability(new_due, new_unlock, new_lock) {
        let has_ov_param = ap.get("assignment_overrides").is_some_and(|v| !is_empty_collection_param(v));
        let has_existing_ov = store::any_override_row(pool, asg_id).await?;
        if !has_ov_param && !has_existing_ov {
            invalid.add(Check::DueDate, "must be between availability dates", None);
        }
    }

    // Validate & plan `assignment_overrides` BEFORE mutating anything.
    let mut topic_batch_error = None;
    let ov_plan = if ap.contains_key("assignment_overrides") {
        let uid = me.expect("require_user");
        match super::overrides::try_prepare_sync_assignment_overrides(
            pool,
            course.id,
            &existing,
            match caller {
                UpdateCaller::Topic { group_category, .. } => new_group_category_id.or(group_category),
                UpdateCaller::Rest => new_group_category_id,
            },
            peer_review_flag,
            ap.get("assignment_overrides"),
            &mut perm,
            uid,
            &super::overrides::ZoneNow::of(&call.ctx).await?,
        )
        .await?
        {
            Ok(plan) => Some(plan),
            Err(err_json) => {
                let body = super::overrides::invalid_record_errors_from_override_json(&err_json);
                if !matches!(caller, UpdateCaller::Topic { rest: false, .. }) {
                    return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
                }
                topic_batch_error = Some(body);
                None
            }
        }
    } else {
        None
    };
    let overrides_affected = ov_plan.as_ref().map_or(0, |p| p.affected_count());

    let mut new_only_visible = if let Some(p) = ap.get("only_visible_to_overrides") {
        param_to_bool(p)
    } else {
        existing.only_visible_to_overrides
    };
    if ap.get("due_at").and_then(Param::text).is_some_and(|s| !s.is_empty()) && existing.only_visible_to_overrides {
        let dates_unchanged = new_due == existing.due_at;
        let param_ov = ap.get("only_visible_to_overrides").is_some_and(param_to_bool);
        let vis_unchanged = param_ov == existing.only_visible_to_overrides;
        if !vis_unchanged || (!dates_unchanged && !param_ov) {
            new_only_visible = false;
        }
    }

    let new_group_id = match requested_group_id {
        Some(gid) => store::find_active_assignment_group(pool, course.id, gid)
            .await?
            .map(|g| g.id)
            .or(existing.assignment_group_id),
        None => existing.assignment_group_id,
    };

    let new_peer_reviews = ap
        .get("peer_reviews")
        .map(param_to_bool)
        .unwrap_or(existing.peer_reviews);
    // an external tool assignment: `peer_reviews = false`, and its tag (`update_only`)
    let new_peer_reviews = new_peer_reviews && new_sub_types != "external_tool";

    // `anonymous_grading` update (gated on `anonymous_marking` feature)
    let new_anonymous_grading = if ap.contains_key("anonymous_grading")
        && course_feature_enabled(&call, course.id, "anonymous_marking").await?
    {
        ap.get("anonymous_grading").is_some_and(param_to_bool)
    } else {
        existing.anonymous_grading
    };
    let anon_changed = new_anonymous_grading != existing.anonymous_grading;
    let gc_changed = new_group_category_id != existing.group_category_id;
    if anon_changed {
        if new_group_category_id.is_some() && !gc_changed {
            invalid.add(Check::AnonymousGrading, "Group assignments can't be anonymously graded", None);
        }
        if gc_changed && new_group_category_id.is_some() && new_anonymous_grading {
            invalid.add(Check::AnonymousBase, "Can't enable anonymous grading and group assignments together", None);
        }
    }
    let became_anonymous = !existing.anonymous_grading && new_anonymous_grading;
    let new_anon_instr_ann = ap.get("anonymous_instructor_annotations").map(param_to_bool);
    let new_freeze_on_copy = ap.get("freeze_on_copy").map(param_to_bool);
    if (reports.turnitin.is_some() || reports.vericite.is_some()) && store::assignment_has_submitted_submissions(pool, asg_id).await? {
        let msg = "The plagiarism platform settings can't be changed because students have already submitted on this assignment";
        if reports.turnitin.is_some() { invalid.add(Check::Turnitin, msg, None); }
        if reports.vericite.is_some() { invalid.add(Check::Vericite, msg, None); }
    }
    let new_suppress_from_gradebook = suppression(pool, course.root_account_id, ap.get("suppress_assignment")).await?;

    let gradeable_for_mod = !matches!(new_sub_types.as_str(), "not_graded" | "wiki_page") && new_grading_type != "not_graded";
    let moderation_off = existing.moderated_grading && ap.get("moderated_grading").is_some_and(|p| !param_to_bool(p));
    let moderation_changed = moderation_on || moderation_off;
    let moderation: Option<super::moderation::Plan> = if moderation_on || existing.moderated_grading {
        if moderation_changed && gradeable_for_mod && canvas_db::assignments_submittable::moderation_grades_exist(pool, asg_id).await? {
            invalid.add(
                Check::ModeratedGrading,
                "Moderated grading setting cannot be changed if graded submissions exist",
                None,
            );
            None
        } else if moderation_off {
            if existing.grader_section_id.is_some() {
                invalid.add(Check::GraderSection, "must be blank", Some("present"));
            }
            None
        } else {
            match super::moderation::plan(
                &call,
                course.id,
                ap,
                Some(&existing),
                gradeable_for_mod,
                new_group_category_id.is_some(),
                new_peer_reviews,
            )
            .await
            {
                Ok(p) => Some(p),
                Err(super::moderation::PlanError::ApiValidation(body)) => {
                    return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
                }
                Err(super::moderation::PlanError::ModelValidation(errs)) => {
                    for (attr, _, kind, msg) in errs {
                        let check = match attr {
                            "moderated_grading" => Check::ModeratedGrading,
                            "grader_count" => Check::GraderCount,
                            "grader_section" => Check::GraderSection,
                            "final_grader" => Check::FinalGrader,
                            _ => Check::ModeratedGrading,
                        };
                        invalid.add(check, msg, Some(kind));
                    }
                    None
                }
                Err(super::moderation::PlanError::Fb(f)) => return Err(f),
            }
        }
    } else {
        None
    };

    // Lifecycle check: recompute SubmissionLifecycleManager + Course#recompute_student_scores
    // (inline in test_mode, Ruby jobs otherwise).
    let lifecycle_changed = moderation_changed
        || new_due != existing.due_at
        || new_unlock != existing.unlock_at
        || new_lock != existing.lock_at
        || new_only_visible != existing.only_visible_to_overrides
        || new_workflow_state != existing.workflow_state
        || new_points != existing.points_possible
        || new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
        || new_sub_types != existing.submission_types.as_deref().unwrap_or("none")
        || new_group_id != existing.assignment_group_id
        || overrides_affected > 0
        // a change, not the key alone: an unchanged column saves nothing
        || ap.get("omit_from_final_grade").is_some_and(|v| param_to_bool(v) != existing.omit_from_final_grade)
        || ap.get("hide_in_gradebook").is_some_and(|v| param_to_bool(v) != existing.hide_in_gradebook);
    // From a REST topic save, `update_cached_due_dates?` is what reaches
    // `SubmissionLifecycleManager`: a points or grading change alone doesn't
    let rest_topic_slm = !matches!(caller, UpdateCaller::Topic { rest: true, .. })
        || new_due != existing.due_at
        || new_workflow_state != existing.workflow_state
        || new_only_visible != existing.only_visible_to_overrides;
    let needs_slm = lifecycle_changed && (has_students || has_subs) && rest_topic_slm;
    // From a topic, `SubmissionLifecycleManager.recompute` runs the way Rails runs
    // `delay_if_production` work: inline in test mode, as a job otherwise.
    let inline_slm = call.ctx.app.test_mode && needs_slm;
    let (deprioritize_nonactive, checkpoints_enabled) = if inline_slm {
        let dep = perm
            .ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?;
        let cp = perm
            .ask(|p| p.feature_enabled(AccountId(course.account_id), "discussion_checkpoints"))
            .await?;
        (dep, cp)
    } else {
        (false, false)
    };

    let tool_attrs = ap.get("external_tool_tag_attributes");
    let tool_tag = match plan_tool_tag(&call, course.id, Some(asg_id), tool_attrs, None, new_sub_types == "external_tool").await? {
        Ok(t) => t,
        Err(response) => return Ok(response),
    };
    let primary = match tool_tag.as_ref().and_then(|t| t.tool_13) {
        Some(tool) if !store::assignment_has_line_items(pool, asg_id).await? => {
            let context = rows.assignments.get(&asg_id).and_then(|a| a.lti_context_id.clone())
                .ok_or_else(|| Fallback::raised("ActiveRecord::RecordInvalid", "missing LTI context".to_string()))?;
            Some((tool, context))
        }
        _ => None,
    };
    let mut rl_update = None;
    if primary.is_none() {
        let tag_is_1_3 = tool_tag.as_ref().is_some_and(|t| t.tool_13.is_some());
        // `update_line_items`, planned before any write
        let changed = new_title != existing.title.clone().unwrap_or_default()
            || new_points != existing.points_possible
            || new_due != existing.due_at
            || new_unlock != existing.unlock_at;
        let attrs = ap.get("external_tool_tag_attributes");
        let fields = super::resource_links::LineItemFields { label: &new_title, score_maximum: new_points.unwrap_or(0.0), start: new_unlock, end: new_due };
        rl_update = match super::resource_links::plan_update(pool, asg_id, attrs, tag_is_1_3, changed.then_some(fields)).await {
            Ok(u) => u,
            Err(super::resource_links::PlanError::InvalidCustomParams) => {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "errors": {
                            "custom_params": [{
                                "attribute": "custom_params",
                                "type": "invalid",
                                "message": "Invalid custom parameters. Please ensure they match the LTI 1.3 specification."
                            }]
                        }
                    }),
                ));
            }
            Err(super::resource_links::PlanError::Fb(f)) => return Err(f),
        };
    }
    let new_automatic_peer_reviews = ap
        .get("automatic_peer_reviews")
        .map(param_to_bool)
        .unwrap_or(existing.automatic_peer_reviews);
    let new_peer_review_count = if let Some(p) = ap.get("peer_review_count") {
        match p {
            Param::Null => Some(0),
            _ => Some(param_to_i32(p).unwrap_or(0)),
        }
    } else {
        existing.peer_review_count
    };
    let new_peer_reviews_due_at =
        parse_opt_date_update("peer_reviews_assign_at", existing.peer_reviews_due_at)?;
    let new_intra_group_peer_reviews = ap
        .get("intra_group_peer_reviews")
        .map(param_to_bool)
        .unwrap_or(existing.intra_group_peer_reviews);
    let new_anonymous_peer_reviews = ap
        .get("anonymous_peer_reviews")
        .map(param_to_bool)
        .unwrap_or(existing.anonymous_peer_reviews);
    let pr_sub_req = ap.get("peer_review_submission_required").map(|v| match v {
        Param::Null => true,
        _ => param_to_bool(v),
    });
    let pr_across_sec = ap.get("peer_review_across_sections").map(|v| match v {
        Param::Null => false,
        _ => param_to_bool(v),
    });
    let eff_pr_sub_req = pr_sub_req.unwrap_or(existing.peer_review_submission_required);
    let eff_pr_across_sec = pr_across_sec.unwrap_or(existing.peer_review_across_sections);


    let existing_pr_sub = store::find_peer_review_sub_full(pool, asg_id).await?;
    let mut pr_has_completed_cached: Option<bool> = None;
    let check_pr_completed = |cached: Option<bool>| async move {
        if let Some(v) = cached {
            Ok(v)
        } else {
            store::assignment_has_completed_peer_review_submissions(pool, asg_id).await
        }
    };

    if existing.peer_reviews && !new_peer_reviews && existing_pr_sub.is_some() {
        if !peer_review_flag {
            invalid.add(
                Check::PeerReviews,
                "cannot be disabled for assignments with graded peer reviews in legacy mode",
                None,
            );
        } else {
            let completed = check_pr_completed(pr_has_completed_cached).await?;
            pr_has_completed_cached = Some(completed);
            if completed {
                invalid.add(
                    Check::PeerReviews,
                    "cannot be disabled for assignments with graded peer reviews when students have already submitted reviews",
                    None,
                );
            }
        }
    }
    if new_peer_reviews
        && existing_pr_sub.is_some()
        && new_peer_review_count != existing.peer_review_count
    {
        let completed = check_pr_completed(pr_has_completed_cached).await?;
        pr_has_completed_cached = Some(completed);
        if completed {
            invalid.add(
                Check::PeerReviewCount,
                "Students have already submitted peer reviews, so reviews required and points cannot be changed.",
                None,
            );
        }
    }

    let pr_plan = if new_peer_reviews && peer_review_flag && (existing_pr_sub.is_some() || !existing.peer_reviews) {
        match super::peer_review_crud::parse_peer_review_params(ap.get("peer_review")) {
            Err(e) => Some(Err(e)),
            Ok(parsed_pr) => {
                let mut pr_pts_blocked = false;
                if let Some(ref ex_sub) = existing_pr_sub {
                    if let super::peer_review_crud::FieldUpdate::Set(new_pr_pts) = parsed_pr.points_possible {
                        if new_pr_pts != ex_sub.points_possible {
                            let completed = check_pr_completed(pr_has_completed_cached).await?;
                            if completed {
                                pr_pts_blocked = true;
                            }
                        }
                    }
                }
                if pr_pts_blocked {
                    Some(Err(super::peer_review_crud::PrPlanError::ModelInvalid(
                        "Points possible Students have already submitted peer reviews, so reviews required and points cannot be changed.",
                    )))
                } else {
                let parent_ovs_after = if let Some(ref p) = ov_plan {
                    p.planned_parent_overrides(pool).await?
                } else {
                    let cur_ovs = store::all_active_overrides_for_assignment(pool, asg_id).await?;
                    let adhoc_ids: Vec<i64> = cur_ovs
                        .iter()
                        .filter(|o| o.set_type.as_deref() == Some("ADHOC"))
                        .map(|o| o.id)
                        .collect();
                    let mut sids_map: HashMap<i64, Vec<i64>> = HashMap::new();
                    if !adhoc_ids.is_empty() {
                        for row in adb::override_students(pool, &adhoc_ids).await? {
                            sids_map
                                .entry(row.assignment_override_id)
                                .or_default()
                                .push(row.user_id);
                        }
                        for list in sids_map.values_mut() {
                            list.sort();
                            list.dedup();
                        }
                    }
                    cur_ovs
                        .into_iter()
                        .map(|o| {
                            let st = o.set_type.clone().unwrap_or_default();
                            let student_ids = sids_map.remove(&o.id).unwrap_or_default();
                            super::overrides::PlannedParentOverride {
                                set_type: st,
                                set_id: o.set_id,
                                student_ids,
                                due_at: if o.due_at_overridden { o.due_at } else { None },
                                unlock_at: if o.unlock_at_overridden { o.unlock_at } else { None },
                                lock_at: if o.lock_at_overridden { o.lock_at } else { None },
                            }
                        })
                        .collect()
                };
                Some(
                    super::peer_review_crud::plan_peer_review_sync(
                        pool,
                        &super::peer_review_crud::ParentSnapshotForPr {
                            course_id: course.id,
                            account_id: course.account_id,
                            submission_types: &new_sub_types,
                            group_category_id: new_group_category_id,
                            due_at: new_due,
                            unlock_at: new_unlock,
                            lock_at: new_lock,
                        },
                        existing_pr_sub.clone(),
                        &parsed_pr,
                        &parent_ovs_after,
                    )
                    .await,
                )
                }
            }
        }
    } else {
        None
    };
    enum PrUpdateErr {
        Invalid(String),
        ModelInvalid(&'static str),
        NotFound,
        Raised(&'static str, String),
    }
    // a `PeerReviewError` rolls the save back after the parent's own validations
    let (pr_plan, pr_err) = match pr_plan {
        None => (None, None),
        Some(Ok(p)) => (Some(p), None),
        Some(Err(super::peer_review_crud::PrPlanError::Db(f))) => return Err(f),
        Some(Err(super::peer_review_crud::PrPlanError::Invalid(msg))) => (None, Some(PrUpdateErr::Invalid(msg))),
        Some(Err(super::peer_review_crud::PrPlanError::ModelInvalid(msg))) => (None, Some(PrUpdateErr::ModelInvalid(msg))),
        Some(Err(super::peer_review_crud::PrPlanError::NotFound)) => (None, Some(PrUpdateErr::NotFound)),
        Some(Err(super::peer_review_crud::PrPlanError::Raised(cls, msg))) => (None, Some(PrUpdateErr::Raised(cls, msg))),
    };
    let pr_inline_slm = call.ctx.app.test_mode && has_students && pr_plan.is_some();
    let pr_deprioritize_nonactive = if pr_inline_slm {
        if inline_slm {
            deprioritize_nonactive
        } else {
            perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
                .await?
        }
    } else {
        false
    };

    let new_omit = ap.get("omit_from_final_grade").map(param_to_bool).unwrap_or(existing.omit_from_final_grade);
    let new_hide = ap.get("hide_in_gradebook").map(param_to_bool).unwrap_or(existing.hide_in_gradebook);
    // `before_validation` clears an ungradeable assignment's points
    let gradeable = !matches!(new_sub_types.as_str(), "not_graded" | "wiki_page");
    let assigned_points = new_points;
    let new_points = new_points.filter(|_| gradeable);
    invalid.points(new_points, existing.points_possible, true);
    invalid.hide_in_gradebook(new_hide, new_omit, new_points);

    let new_position = ap.get("position").and_then(param_to_i32).or(existing.position);
    let new_post_to_sis = ap.get("post_to_sis").map(param_to_bool).unwrap_or(existing.post_to_sis)
        && new_grading_type != "not_graded";
    // `assignment_name_length_ok?`: `max_name_length` is the account's SIS limit with `post_to_sis`
    let max_name_len = if new_post_to_sis && new_grading_type != "not_graded" {
        sis_max_name_len.unwrap_or(255)
    } else {
        255
    };
    if new_title.chars().count() > max_name_len {
        invalid.title_too_long_max(max_name_len);
    }
    let new_important_dates = ap.get("important_dates").map(param_to_bool).unwrap_or(existing.important_dates);

    let new_allowed_attempts = if let Some(p) = ap.get("allowed_attempts") {
        match p {
            Param::Null => None,
            p if p.text().is_some_and(|s| s.trim().is_empty()) => None,
            _ => match param_to_i32(p) {
                Some(-1) if existing.allowed_attempts.is_none() => None,
                Some(-1) => Some(-1),
                Some(v) => {
                    if v <= 0 {
                        invalid.allowed_attempts();
                    }
                    Some(v)
                }
                None => {
                    invalid.allowed_attempts_not_a_number();
                    existing.allowed_attempts
                }
            },
        }
    } else {
        existing.allowed_attempts
    };
    let effective_allowed_attempts = if matches!(new_sub_types.as_str(), "none" | "on_paper") {
        None
    } else {
        new_allowed_attempts
    };

    let new_allowed_extensions: Option<String> = if ap.contains_key("allowed_extensions") {
        match ap.get("allowed_extensions") {
            None | Some(Param::Null) => None,
            Some(Param::List(items)) => {
                let mut exts = Vec::with_capacity(items.len());
                for item in items {
                    if let Some(s) = item.text() {
                        let clean = s.trim().trim_start_matches('.').to_ascii_lowercase();
                        exts.push(canvas_core::yaml::Value::Str(clean));
                    }
                }
                if exts.is_empty() {
                    None
                } else {
                    let encoded = canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(exts));
                    if encoded.len() > 255 {
                        invalid.allowed_extensions_too_long();
                    }
                    Some(encoded)
                }
            }
            Some(p) => match p.text() {
                Some(s) if !s.is_empty() => {
                    let exts: Vec<canvas_core::yaml::Value> = s
                        .split(|c: char| c.is_ascii_whitespace() || c == ',')
                        .filter(|t| !t.is_empty())
                        .map(|t| canvas_core::yaml::Value::Str(t.trim().trim_start_matches('.').to_ascii_lowercase()))
                        .collect();
                    if exts.is_empty() {
                        None
                    } else {
                        let encoded = canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(exts));
                        if encoded.len() > 255 {
                            invalid.allowed_extensions_too_long();
                        }
                        Some(encoded)
                    }
                }
                _ => None,
            },
        }
    } else {
        existing.allowed_extensions.clone()
    };

    // `update_api_assignment` sets it; the calendar's plain `update` doesn't
    let time_zone_edited = if entry != UpdateEntry::Calendar && ap.get("due_at").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        Some(zone_name.as_str())
    } else {
        None
    };
    // `infer_all_day` in the zone of `time_zone_edited` after the update, else `Time.zone`
    let edited_zone = match time_zone_edited {
        Some(_) => zone.clone(),
        None => match store::assignment_time_zone_edited(pool, asg_id).await? {
            Some(name) if !name.is_empty() => crate::routes::calendar::tz::CalTz::resolve(Some(&name))?,
            _ => zone.clone(),
        },
    };
    let (all_day, all_day_date) = all_day_interpretation(
        new_due.map(|d| edited_zone.utc_to_local(d)),
        existing.due_at.map(|d| edited_zone.utc_to_local(d)),
        existing.all_day,
        existing.all_day_date,
    );

    let associations = if new_description != existing.description {
        let a = plan_description_associations(
            &call,
            new_description.as_deref(),
            Some(asg_id),
            course.id,
            course.root_account_id,
        )
        .await?;
        check_description_renders(&call, new_description.as_deref(), course.id).await?;
        Some(a)
    } else {
        None
    };
    // `frozen_atts_not_altered`: check locked attributes on frozen copy
    if let Some(ref raw_freezer) = freezer_raw {
        let checks: &[(&'static str, bool)] = &[
            ("title", new_title != existing.title.as_deref().unwrap_or("")),
            ("description", new_description != existing.description),
            ("lock_at", new_lock != existing.lock_at),
            ("points_possible", new_points != existing.points_possible),
            ("grading_type", new_grading_type != existing.grading_type.as_deref().unwrap_or("points")),
            ("submission_types", new_sub_types != existing.submission_types.as_deref().unwrap_or("none")),
            ("assignment_group_id", new_group_id != existing.assignment_group_id),
            ("allowed_extensions", new_allowed_extensions != existing.allowed_extensions),
            ("group_category_id", new_group_category_id != existing.group_category_id),
            ("peer_reviews", new_peer_reviews != existing.peer_reviews),
            ("workflow_state", new_workflow_state != existing.workflow_state),
        ];
        for (att, changed) in checks {
            if *changed && super::groups_api::freezer_attr_enabled(raw_freezer, att) {
                invalid.add_owned(
                    Check::FrozenAttr(att),
                    format!("You don't have permission to edit the locked attribute {att}"),
                    None,
                );
            }
        }
    }
    let new_topic = if matches!(caller, UpdateCaller::Rest) && linked.is_none() && new_sub_types == "discussion_topic" {
        Some(NewTopic::plan(&call, &course, new_description.as_deref()).await?)
    } else {
        None
    };
    let linked_associations = match linked
        .as_ref()
        .and_then(|l| l.changed_html_owner(new_description.as_deref()))
    {
        Some((class, id)) => {
            let plan = plan_html_associations(
                &call,
                class,
                new_description.as_deref(),
                Some(id),
                course.id,
                course.root_account_id,
            )
            .await?;
            Some((id, plan))
        }
        None => None,
    };
    let submittable_plan = match &linked {
        Some(l) => Some(
            super::submittable::plan(
                &call,
                l,
                &super::submittable::Saved {
                    course_id: course.id,
                    title: &new_title,
                    description: new_description.as_deref(),
                    due_at: new_due,
                    unlock_at: new_unlock,
                    lock_at: new_lock,
                    points_possible: new_points,
                    assignment_group_id: new_group_id,
                    published: new_workflow_state == "published",
                    dates_changed: new_due != existing.due_at || new_unlock != existing.unlock_at || new_lock != existing.lock_at,
                },
                now,
                &zone,
            )
            .await?,
        ),
        None => None,
    };
    let auditable_update =
        moderation.is_some() || became_anonymous || existing.anonymous_grading || existing.moderated_grading || anon_changed;
    let audited_before = if auditable_update {
        Some(super::moderation::audited(pool, asg_id).await?)
    } else {
        None
    };
    let old_settings = canvas_db::assignments_submittable::assignment_settings(pool, asg_id).await?;
    let ldb_settings = lockdown_browser_settings(ap, old_settings.as_deref())?;
    // simply_versioned and `update_submissions_later` need the row before the save
    let pre_attrs = av::load_attrs(pool, asg_id)
        .await?;
    let pre_override_stamps = av::override_stamps(pool, asg_id).await?;
    let points_resave = new_points != existing.points_possible && has_subs;
    let asg_mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_title != existing.title.as_deref().unwrap_or("") {
        mc_changed.push("title");
    }
    if new_description != existing.description {
        mc_changed.push("description");
    }
    if new_group_id != existing.assignment_group_id {
        mc_changed.push("assignment_group_id");
    }
    if new_grading_type != existing.grading_type.as_deref().unwrap_or("points") {
        mc_changed.push("grading_type");
    }
    if new_omit != existing.omit_from_final_grade {
        mc_changed.push("omit_from_final_grade");
    }
    if new_sub_types != existing.submission_types.as_deref().unwrap_or("none") {
        mc_changed.push("submission_types");
    }
    if new_group_category_id != existing.group_category_id {
        mc_changed.push("group_category_id");
    }
    if new_grade_group_indiv != existing.grade_group_students_individually {
        mc_changed.push("grade_group_students_individually");
    }
    if new_peer_reviews != existing.peer_reviews {
        mc_changed.push("peer_reviews");
    }
    if new_peer_reviews_due_at != existing.peer_reviews_due_at {
        mc_changed.push("peer_reviews_due_at");
    }
    if effective_allowed_attempts != existing.allowed_attempts {
        mc_changed.push("allowed_attempts");
    }
    if new_due != existing.due_at {
        mc_changed.push("due_at");
    }
    if new_lock != existing.lock_at {
        mc_changed.push("lock_at");
    }
    if new_unlock != existing.unlock_at {
        mc_changed.push("unlock_at");
    }
    if new_points != existing.points_possible {
        mc_changed.push("points_possible");
    }
    if new_workflow_state != existing.workflow_state {
        mc_changed.push("workflow_state");
    }
    // `assignment_editable_fields_valid?`: a constrained user's changes to a
    // gradeable assignment due in a closed grading period, before the save's validations
    // `in_closed_grading_period?` is asked (and memoized) before the gradeable check
    let pre_in_closed = if gp_constrained {
        Some(
            !canvas_db::serializer_assignment_rows::assignments_in_closed_grading_period(pool, course.id, &[asg_id], now)
                .await?
                .is_empty(),
        )
    } else {
        None
    };
    let was_gradeable = !matches!(existing.submission_types.as_deref().unwrap_or("none"), "not_graded" | "wiki_page");
    if pre_in_closed == Some(true) && (gradeable || was_gradeable) {
        let document = annotatable.as_ref().map(|plan| plan.source.id).or(kept_document);
        let flag_changed = |key: &str, value: Option<bool>| {
            value.is_some_and(|v| pre_attrs.get(key).and_then(canvas_core::yaml::Value::as_bool) != Some(v))
        };
        let changed = [
            ("turnitin_enabled", reports.turnitin.is_some()),
            ("vericite_enabled", reports.vericite.is_some()),
            ("turnitin_settings", reports.settings.is_some()),
            ("settings", ldb_settings.is_some()),
            ("integration_data", new_integration_data != existing.integration_data),
            ("anonymous_instructor_annotations", flag_changed("anonymous_instructor_annotations", new_anon_instr_ann)),
            ("freeze_on_copy", flag_changed("freeze_on_copy", new_freeze_on_copy)),
            ("suppress_assignment", flag_changed("suppress_assignment", new_suppress_from_gradebook)),
            ("ab_guid", new_ab_guid.as_ref().is_some_and(|ids| {
                let old = pre_attrs.get("ab_guid").and_then(canvas_core::yaml::Value::as_array).unwrap_or_default();
                !old.iter().filter_map(canvas_core::yaml::Value::as_str).eq(ids.iter().map(String::as_str))
            })),
            // Field protection precedes the model's graded-submissions validation.
            ("moderated_grading", moderation_changed),
            ("grader_count", moderation_off || (moderation_on || existing.moderated_grading)
                && ap.get("grader_count").is_some_and(|p| param_to_i32(p) != existing.grader_count)),
            ("final_grader_id", moderation.as_ref().is_some_and(|m| m.final_grader_id != existing.final_grader_id)),
            ("grader_section_id", moderation.as_ref().is_some_and(|m| m.grader_section_id != existing.grader_section_id)),
            (
                "annotatable_attachment_id",
                document != existing.annotatable_attachment_id,
            ),
            ("title", new_title != existing.title.as_deref().unwrap_or("")),
            ("description", new_description != existing.description),
            ("assignment_group_id", new_group_id != existing.assignment_group_id),
            ("position", new_position != existing.position),
            ("points_possible", assigned_points != existing.points_possible),
            ("grading_type", new_grading_type != existing.grading_type.as_deref().unwrap_or("points")),
            ("grading_standard_id", new_grading_standard_id != existing.grading_standard_id),
            ("submission_types", new_sub_types != existing.submission_types.as_deref().unwrap_or("none")),
            ("workflow_state", new_workflow_state != existing.workflow_state),
            ("due_at", new_due != existing.due_at),
            ("unlock_at", new_unlock != existing.unlock_at),
            ("lock_at", new_lock != existing.lock_at),
            ("only_visible_to_overrides", new_only_visible != existing.only_visible_to_overrides),
            ("omit_from_final_grade", new_omit != existing.omit_from_final_grade),
            ("hide_in_gradebook", new_hide != existing.hide_in_gradebook),
            ("post_to_sis", new_post_to_sis != existing.post_to_sis),
            ("peer_reviews", new_peer_reviews != existing.peer_reviews),
            ("automatic_peer_reviews", new_automatic_peer_reviews != existing.automatic_peer_reviews),
            ("peer_review_count", new_peer_review_count != existing.peer_review_count),
            ("peer_reviews_due_at", new_peer_reviews_due_at != existing.peer_reviews_due_at),
            ("intra_group_peer_reviews", new_intra_group_peer_reviews != existing.intra_group_peer_reviews),
            ("anonymous_peer_reviews", new_anonymous_peer_reviews != existing.anonymous_peer_reviews),
            ("group_category_id", new_group_category_id != existing.group_category_id),
            ("grade_group_students_individually", new_grade_group_indiv != existing.grade_group_students_individually),
            ("allowed_attempts", effective_allowed_attempts != existing.allowed_attempts),
            ("allowed_extensions", new_allowed_extensions != existing.allowed_extensions),
            ("important_dates", new_important_dates != existing.important_dates),
            ("sis_source_id", new_sis_source_id != existing.sis_source_id),
            ("integration_id", new_integration_id != existing.integration_id),
            ("anonymous_grading", anon_changed),
        ];
        // Changes on the associated tool tag are not assignment columns.
        let changed: Vec<&str> = changed.iter().filter(|c| c.1).map(|c| c.0).collect();
        if let Some(body) = super::grading_periods::closed_period_field_errors(pool, &changed).await? {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
        }
    }
    let restricted = crate::master_courses::check_child_write_restrictions(
        pool,
        asg_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::Assignment,
        &mc_changed,
    )
    .await?;
    if let Some(msg) = restricted {
        invalid.add_owned(Check::AnonymousBase, msg.clone(), Some(msg));
    }
    if !invalid.is_empty() {
        if entry != UpdateEntry::Api {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, invalid.render(entry == UpdateEntry::Nested)));
        }
        // Rails copies the source during attribute assignment, before validation.
        if let Some(plan) = &annotatable {
            apply_annotatable(&call, &course, plan, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, invalid.render(true)));
    }
    // `update_api_assignment_with_overrides`: `grading_periods_allow_assignment_overrides_batch_update?`
    if gp_constrained {
        if let Some(plan) = &ov_plan {
            let periods = canvas_db::quizzes_store::course_grading_periods(pool, course.id).await?;
            if let Some(msg) = plan.closed_grading_period_error(pool, &periods, now).await? {
                return Ok(super::grading_periods::forbidden(&call, "due_at", msg));
            }
        }
    }
    if let Some(err) = pr_err {
        match err {
            PrUpdateErr::Invalid(msg) => {
                let msg = format!("Peer Review: {msg}");
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "base": [{ "attribute": Value::Null, "message": msg, "type": msg }] } }),
                ));
            }
            PrUpdateErr::ModelInvalid(msg) => {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "invalid_record": [{ "attribute": "invalid_record", "message": msg, "type": msg }] } }),
                ));
            }
            PrUpdateErr::NotFound => return Ok(call.error(ApiError::NotFound)),
            PrUpdateErr::Raised(cls, msg) => return Err(Fallback::raised(cls, msg)),
        }
    }
    // Calendar updates only the parent's due date. Other checkpoint
    // parents dispatch through the reply-to-topic checkpoint.
    let update_broadcasts = if notifications_exist && (!existing.has_sub_assignments || entry == UpdateEntry::Calendar) {
        let published = new_workflow_state == "published";
        let just_published = published && existing.workflow_state != "published";
        // `context_sendable?`; `plan_assignment` skips a concluded course
        let sendable = cmeta.workflow_state == "available";
        let mut notes = Vec::new();
        if sendable
            && published
            && existing.workflow_state == "published"
            && existing.due_at.map(|d| d.and_utc().timestamp().div_euclid(60))
                != new_due.map(|d| d.and_utc().timestamp().div_euclid(60))
            && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
        {
            notes.push(crate::notifications::AssignmentNote::DueDateChanged);
        }
        if sendable
            && published
            && !existing.muted
            && !just_published
            && (new_points != existing.points_possible || ap.get("notify_of_update").is_some_and(param_to_bool))
        {
            notes.push(crate::notifications::AssignmentNote::Changed);
        }
        if sendable && just_published {
            notes.push(crate::notifications::AssignmentNote::Created);
        }
        let mut out = Vec::new();
        for note in notes {
            if preflight_note(pool, &course, note, now).await? {
                out.push(note);
            }
        }
        out
    } else {
        Vec::new()
    };
    if start_clone && let Some(source) = rows.assignments.get(&asg_id).and_then(|a| a.duplicate_of_id)
        && let Some(original) = adb::assignments(pool, &[source]).await?.first()
    {
        if call.ctx.app.test_mode {
            let ok = crate::routes::outcomes_rubrics::outcomes_service::batch_clone(
                &call, course.root_account_id, source, asg_id, course.id, original.context_id,
            ).await.map_err(Fallback::after_write)?;
            if !ok && !ap.contains_key("alignment_cloned_successfully") {
                new_workflow_state = "failed_to_clone_outcome_alignment".into();
            }
        } else {
            use canvas_jobs::ruby::{self, PerformableMethod, RubyJob};
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Assignment", asg_id, "call_outcome_alignment_service_clone"),
            );
            let opts = ruby::RubyOptions {
                priority: canvas_jobs::queue::priority::LOW,
                shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
                ..Default::default()
            };
            let mut conn = pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
        }
    }
    if let Some(plan) = &submittable_plan {
        // `process_if_quiz` (`before_save`) saves quiz dates before the assignment saves & versions.
        super::submittable::apply_quiz_dates(pool, plan, now).await?;
    }
    let document = match &annotatable {
        Some(plan) => Some(
            apply_annotatable(&call, &course, plan, now)
                .await
                .map_err(Fallback::after_write)?,
        ),
        None => kept_document,
    };
    store::update_assignment(
        pool,
        &store::UpdateAssignmentRow {
            id: asg_id,
            old_assignment_group_id: existing.assignment_group_id,
            assignment_group_id: new_group_id,
            title: &new_title,
            description: new_description.as_deref(),
            position: new_position,
            points_possible: new_points,
            grading_type: &new_grading_type,
            grading_standard_id: new_grading_standard_id,
            submission_types: &new_sub_types,
            annotatable_attachment_id: document,
            workflow_state: &new_workflow_state,
            due_at: new_due,
            unlock_at: new_unlock,
            lock_at: new_lock,
            all_day,
            all_day_date,
            only_visible_to_overrides: new_only_visible,
            omit_from_final_grade: new_omit,
            hide_in_gradebook: new_hide,
            post_to_sis: new_post_to_sis,
            peer_reviews: new_peer_reviews,
            automatic_peer_reviews: new_automatic_peer_reviews,
            peer_review_count: new_peer_review_count,
            peer_reviews_due_at: new_peer_reviews_due_at,
            intra_group_peer_reviews: new_intra_group_peer_reviews,
            anonymous_peer_reviews: new_anonymous_peer_reviews,
            group_category_id: new_group_category_id,
            grade_group_students_individually: new_grade_group_indiv,
            allowed_attempts: effective_allowed_attempts,
            allowed_extensions: new_allowed_extensions.as_deref(),
            important_dates: new_important_dates,
            sis_source_id: new_sis_source_id.as_deref(),
            integration_id: new_integration_id.as_deref(),
            integration_data: new_integration_data.as_deref(),
            time_zone_edited,
            now,
        },
    )
    .await?;
    if let Some(id) = document.filter(|_| document != existing.annotatable_attachment_id) {
        crate::routes::files::render_annotation(&call, id).await.map_err(Fallback::after_write)?;
    }
    if let Some(ref guids) = new_ab_guid {
        store::set_assignment_ab_guid(pool, asg_id, guids).await?;
    }
    reports.apply(pool, asg_id).await?;
    if let Some(plan) = processors {
        plan.apply(&call, asg_id).await.map_err(Fallback::after_write)?;
    }
    if anon_changed || new_anon_instr_ann.is_some() || new_freeze_on_copy.is_some() || new_suppress_from_gradebook.is_some() {
        store::set_assignment_extra_flags(
            pool,
            asg_id,
            anon_changed.then_some(new_anonymous_grading),
            new_anon_instr_ann,
            new_freeze_on_copy,
            new_suppress_from_gradebook,
            None,
            None,
            None,
        )
        .await?;
    }
    if let Some(v) = &ldb_settings {
        store::set_assignment_settings(pool, asg_id, &v.to_string()).await?;
    }
    if moderation_off {
        canvas_db::assignments_submittable::clear_moderation(pool, asg_id).await?;
    } else if let Some(ref m) = moderation {
        super::moderation::apply_columns(pool, asg_id, m).await?;
    }
    if let Some(ref before) = audited_before {
        if moderation_on || became_anonymous {
            super::moderation::apply_audit_and_policy(pool, course.id, asg_id, me, Some(before), now)
                .await
                .map_err(Fallback::after_write)?;
        } else {
            super::moderation::audit(pool, asg_id, me, Some(before), now).await.map_err(Fallback::after_write)?;
        }
    }
    if let Some(tag) = tool_tag {
        tag.apply(pool, asg_id, course.root_account_id, now).await?;
    }
    if let Some((tool, context)) = primary {
        create_primary_link(pool, asg_id, course.root_account_id, tool, &context, tool_attrs, now)
            .await.map_err(Fallback::after_write)?;
    }
    if let Some(u) = &rl_update {
        super::resource_links::apply(pool, u, now).await?;
    }
    if let Some(a) = &associations {
        a.apply(&crate::user_content::Req::from(&call), asg_id).await?;
    }
    if let Some(gs) = new_grading_standard_id {
        store::save_grading_standard_usage(pool, gs, now).await?;
    }

    store::update_assignment_peer_review_flags(pool, asg_id, pr_sub_req, pr_across_sec).await?;

    // `HasContentTags#update_associated_content_tags`: module items follow the title,
    // points and workflow state
    if existing.title.as_deref() != Some(new_title.as_str())
        || existing.points_possible != new_points
        || existing.workflow_state != new_workflow_state
    {
        let tag_state = match new_workflow_state.as_str() {
            "published" => "active",
            "deleted" => "deleted",
            _ => "unpublished",
        };
        store::sync_assignment_content_tags(pool, asg_id, &new_title, tag_state, now).await?;
    }
    // `mark_module_progressions_outdated` when `update_cached_due_dates?`
    if existing.due_at != new_due
        || existing.workflow_state != new_workflow_state
        || existing.only_visible_to_overrides != new_only_visible
        || moderation_changed
    {
        store::mark_course_progressions_outdated(pool, course.id).await?;
    }

    if new_anonymous_peer_reviews != existing.anonymous_peer_reviews {
        store::touch_assessment_requests_for_assignment(pool, asg_id, now).await?;
    }

    if let Some(ref plan) = ov_plan {
        // `assignment_version` is set once the assignment's own version is known
        super::overrides::apply_sync_assignment_overrides(
            pool,
            course.root_account_id,
            asg_id,
            existing.version_number.unwrap_or(0),
            existing.root_account_id,
            plan,
            now,
        )
        .await?;
    }

    // Parent assignment saves (and writes its version) before peer review sub-assignment sync.
    let old_sub_types = existing.submission_types.as_deref().unwrap_or("none");
    let refreshes = usize::from(
        new_workflow_state != existing.workflow_state && matches!(new_workflow_state.as_str(), "published" | "unpublished"),
    ) + usize::from(new_sub_types != old_sub_types && (old_sub_types == "not_graded" || new_sub_types == "not_graded"));
    super::refresh_participation_counts(pool, course.id, refreshes, now).await?;
    if canvas_db::master_courses::is_child_content(asg_mid.as_deref()) && !mc_changed.is_empty() {
        let (target_type, target_id) =
            canvas_db::master_courses::find_assignment_submittable(
                pool,
                asg_id,
                Some(new_sub_types.as_str()),
            )
            .await?
            .unwrap_or(("Assignment", asg_id));
        canvas_db::master_courses::mark_downstream_changes(
            pool,
            target_type,
            target_id,
            canvas_db::master_courses::RestrictedModel::Assignment,
            &mc_changed,
            false,
            now,
        )
        .await?;
    }
    write_update_versions_in(
        pool,
        caller,
        asg_id,
        &pre_attrs,
        &pre_override_stamps,
        (!zone.is_utc()).then_some(&zone),
        &precise,
        match (api_update, ap.contains_key("due_at"), ap.contains_key("assignment_overrides")) {
            (true, true, _) => RestLead::ApiDueAssigned,
            (true, false, overrides) => RestLead::Api { due_at: !overrides },
            (false, _, _) if entry == UpdateEntry::Calendar => RestLead::Calendar,
            (false, due, overrides) => RestLead::Plain { due_at: due || !overrides },
        },
        &lti_resource_link_virtuals(ap),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    // `update_submissions_and_grades_if_details_changed`: graded submissions get
    // their grades recomputed (`delay_if_production.update_student_submissions`)
    if regrade {
        update_student_submissions(&call, course.id, asg_id, me, existing.points_possible, &regrade_ids, true, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    if rest_checkpointed {
        super::checkpoints::sync_from_parent(
            pool,
            &existing,
            &new_workflow_state,
            &new_grading_type,
            new_unlock,
            new_lock,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    let mut pr_slm_id: Option<i64> = None;
    // deleting the PeerReviewSubAssignment changes an assignment's workflow_state too
    if existing.peer_reviews && !new_peer_reviews {
        store::mark_course_progressions_outdated(pool, course.id).await?;
    }
    if existing.peer_reviews && !new_peer_reviews {
        store::soft_delete_allocation_rules(pool, asg_id).await?;
        if peer_review_flag {
            if let Some(ref ex_sub) = existing_pr_sub {
                store::soft_delete_peer_review_sub_assignment(pool, ex_sub.id, now).await?;
            }
        }
    } else if let Some(ref pr_p) = pr_plan {
        let applied = super::peer_review_crud::apply_peer_review_sync(
            pool,
            &super::peer_review_crud::ParentRowForPrSync {
                id: asg_id,
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_group_id: new_group_id,
                title: &new_title,
                description: new_description.as_deref(),
                workflow_state: &new_workflow_state,
                omit_from_final_grade: new_omit,
                peer_reviews: new_peer_reviews,
                automatic_peer_reviews: new_automatic_peer_reviews,
                peer_review_count: new_peer_review_count,
                peer_reviews_due_at: new_peer_reviews_due_at,
                peer_reviews_assigned: existing.peer_reviews_assigned,
                intra_group_peer_reviews: new_intra_group_peer_reviews,
                anonymous_peer_reviews: new_anonymous_peer_reviews,
                peer_review_submission_required: eff_pr_sub_req,
                peer_review_across_sections: eff_pr_across_sec,
                group_category_id: new_group_category_id,
            },
            pr_p,
            now,
        )
        .await?;
        let sub_id = applied.pr_sub_id;
        if applied.created {
            store::create_default_post_policy(pool, course.id, sub_id, course.root_account_id, now).await?;
            let sub_attrs = av::load_attrs(pool, sub_id).await.map_err(crate::api::Fallback::after_write)?;
            let mut tx = pool.begin().await?;
            av::insert_version(&mut tx, sub_id, &sub_attrs.new_record_version_yaml(), now).await?;
            tx.commit().await?;
            if new_workflow_state == "published" && cmeta.workflow_state == "available" {
                if let Some(d) = applied.due_at.filter(|d| *d > now) {
                    canvas_db::checkpoint_writes::insert_due_date_smart_alert(
                        pool,
                        "PeerReviewSubAssignment",
                        sub_id,
                        d,
                        course.root_account_id,
                        now,
                    )
                    .await?;
                }
            }
        } else if applied.changed {
            let sub_attrs = av::load_attrs(pool, sub_id).await.map_err(crate::api::Fallback::after_write)?;
            let mut tx = pool.begin().await?;
            av::insert_version(&mut tx, sub_id, &sub_attrs.version_yaml(&applied.lead), now).await?;
            tx.commit().await?;
            if applied.due_changed
                && new_workflow_state == "published"
                && cmeta.workflow_state == "available"
                && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
            {
                store::sync_due_date_smart_alert_for_type(
                    pool,
                    "PeerReviewSubAssignment",
                    sub_id,
                    course.root_account_id,
                    applied.due_at,
                    now,
                )
                .await?;
            }
            if applied.points_changed && call.ctx.app.test_mode {
                let post_manually = store::assignment_post_manually(pool, course.id, sub_id).await?;
                let checkpoints = course_feature_enabled(&call, course.id, "discussion_checkpoints")
                    .await
                    .map_err(Fallback::after_write)?;
                for sid in store::assignment_submission_ids(pool, sub_id).await? {
                    canvas_db::submissions_grading::resave_submission(pool, sid, post_manually, checkpoints, "MISSING", now)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                }
            }
        }
        if applied.should_recompute {
            pr_slm_id = Some(sub_id);
        }
    }
    if let Some(plan) = &submittable_plan {
        // A quiz version captures the associations the save just replaced.
        if let Some((id, links)) = linked_associations {
            links
                .apply(&crate::user_content::Req::from(&call), id)
                .await
                .map_err(Fallback::after_write)?;
        }
        super::submittable::apply(&call, plan, now).await.map_err(Fallback::after_write)?;
    }
    if linked.is_none() && new_sub_types == "online_quiz" {
        save_new_quiz(pool, &canvas_db::assignments_submittable::NewQuiz {
            published: new_workflow_state == "published",
            course_id: course.id,
            root_account_id: course.root_account_id,
            assignment_id: asg_id,
            title: &new_title,
            description: new_description.as_deref(),
            due_at: new_due,
            unlock_at: new_unlock,
            lock_at: new_lock,
            points_possible: new_points,
            assignment_group_id: new_group_id,
            now,
        }, ov_plan.is_some()).await.map_err(Fallback::after_write)?;
    }
    if let Some(topic) = new_topic {
        topic.save(&call, &course, asg_id, &new_title, new_description.as_deref(), new_workflow_state == "published", now)
            .await.map_err(Fallback::after_write)?;
    }
    // `update_due_date_smart_alerts` when `update_cached_due_dates?`
    if (new_due != existing.due_at
        || new_workflow_state != existing.workflow_state
        || new_only_visible != existing.only_visible_to_overrides)
        && new_workflow_state == "published"
        && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await?
    {
        canvas_db::quizzes_store::sync_due_date_smart_alert(pool, asg_id, new_due, now).await?;
    }

    // `broadcast_notifications` after the save commits, before `SubmissionLifecycleManager.recompute`
    if !update_broadcasts.is_empty() {
        let msg = crate::notifications::AssignmentMsg {
            course_id: course.id,
            assignment_id: asg_id,
            title: new_title.clone(),
            due_at: new_due,
        };
        for note in update_broadcasts {
            send_note(&call, course.root_account_id, note, &msg, deprioritize_nonactive)
                .await.map_err(Fallback::after_write)?;
        }
    }

    let grade_affecting = new_points != existing.points_possible
        || new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
        || new_group_id != existing.assignment_group_id
        || new_workflow_state != existing.workflow_state
        || new_omit != existing.omit_from_final_grade
        || new_hide != existing.hide_in_gradebook
        || new_only_visible != existing.only_visible_to_overrides
        || overrides_affected > 0;
    // `update_grading_period_grades` (an `after_save`, so before the recompute below)
    if grading_periods && new_due != existing.due_at {
        let recomputes_anyway = new_points != existing.points_possible
            || new_workflow_state != existing.workflow_state
            || new_group_id != existing.assignment_group_id
            || new_only_visible != existing.only_visible_to_overrides
            || new_omit != existing.omit_from_final_grade
            || ((new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
                || new_grading_standard_id != existing.grading_standard_id)
                && store::assignment_has_graded_submissions(pool, asg_id).await.map_err(Fallback::after_write)?);
        super::grading_periods::update_grading_period_grades(&call, course.id, existing.due_at, new_due, recomputes_anyway, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(mut body) = topic_batch_error {
        body["id"] = json!(asg_id);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
    }
    if inline_slm {
        // `SubmissionLifecycleManager.recompute(assignment, update_grades: true, executing_user: user)`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: course.id,
                root_account_id: course.root_account_id,
                assignment_ids: &[asg_id],
                // the regrade's recompute already ran, inside the save, with
                // the statistics of the scores before the request
                update_grades: !regrade,
                deprioritize_nonactive,
                checkpoints: checkpoints_enabled,
                executing_user: me,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if needs_slm {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            grade_affecting,
            me,
            "rust:assignments_api#update",
            now,
        )
        .await?;
    }
    // `update_grades_if_details_changed` runs only when nothing was regraded
    if needs_slm && grade_affecting && has_students && !regrade {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }
    // the inline recompute made the selections
    if moderation_on && call.ctx.app.test_mode && !inline_slm {
        super::moderation::create_selections(pool, asg_id, now).await?;
    }
    // `update_submissions_later`: a points change saves every submission
    if points_resave {
        if call.ctx.app.test_mode {
            let post_manually = store::assignment_post_manually(pool, course.id, asg_id).await?;
            let checkpoints = course_feature_enabled(&call, course.id, "discussion_checkpoints").await.map_err(Fallback::after_write)?;
            for sid in store::assignment_submission_ids(pool, asg_id).await? {
                use canvas_db::submissions_grading::{resave_regraded_submission, resave_submission};
                if regrade_ids.contains(&sid) {
                    resave_regraded_submission(pool, sid, post_manually, checkpoints, "MISSING", now).await
                } else {
                    resave_submission(pool, sid, post_manually, checkpoints, "MISSING", now).await
                }
                .map_err(crate::api::Fallback::after_write)?;
            }
        } else {
            enqueue_update_submissions(pool, "Assignment", asg_id, now).await?;
        }
    }
    if let Some(sub_id) = pr_slm_id {
        if has_students {
            if call.ctx.app.test_mode {
                super::slm::recompute(
                    pool,
                    &super::slm::SlmRun {
                        course_id: course.id,
                        root_account_id: course.root_account_id,
                        assignment_ids: &[sub_id],
                        update_grades: true,
                        deprioritize_nonactive: pr_deprioritize_nonactive,
                        checkpoints: false,
                        executing_user: me,
                        late_policy: true,
                    },
                    now,
                )
                .await?;
            } else {
                super::enqueue_slm_recompute(
                    pool,
                    course.id,
                    vec![sub_id],
                    true,
                    me,
                    "rust:assignments_api#update_pr_sub",
                    now,
                )
                .await?;
            }
        }
    }

    // A migration report is fetched only on update, after the save and
    // submission recompute. Never replay the save on an HTTP failure.
    let migration = match ap.get("migrated_urls_report_url").and_then(Param::text).filter(|u| !u.trim().is_empty()) {
        Some(url) => migrated_urls::import(&call, &course, url).await.map_err(Fallback::after_write)?,
        None => None,
    };
    let override_dates = ap.get("override_dates").map(param_to_bool).unwrap_or(true);
    schedule_auto_peer_review(&call, course.id, asg_id, now).await?;
    let mut body = serialize_assignment(&call, course.id, asg_id, override_dates, peer_review_flag).await.map_err(Fallback::after_write)?;
    if let Some(id) = migration {
        body["migrated_urls_content_migration_id"] = json!(id);
    }
    echo_blank_external_data(&mut body, ap);
    if linked.is_none() && new_sub_types == "online_quiz" {
        render_new_quiz(&mut body);
    }
    if let Some(closed) = pre_in_closed {
        // `assignment_editable_fields_valid?` memoized `in_closed_grading_period?` before the save
        if let Some(obj) = body.as_object_mut().filter(|o| o.contains_key("in_closed_grading_period")) {
            obj.insert("in_closed_grading_period".into(), json!(closed));
        }
    }
    Ok(call.json(body))
}

/// Check every possible recipient before writing. The final participant
/// list depends on overrides and module visibility committed by this save.
pub(super) async fn preflight_note(
    pool: &canvas_db::PgPool, course: &canvas_db::serializer_rows::Course,
    note: crate::notifications::AssignmentNote, now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    let mut users = canvas_db::notify_store::course_participants_with_observers_by_date(pool, course.id).await?;
    users.extend(canvas_db::notify_store::course_participating_admin_ids(pool, course.id).await?);
    users.sort_unstable();
    users.dedup();
    Ok(crate::notifications::plan_assignment_override(pool, note, course.id, course.root_account_id, &users, now).await?.is_some())
}

pub(super) async fn send_note(
    call: &Call, root: i64, note: crate::notifications::AssignmentNote,
    msg: &crate::notifications::AssignmentMsg, deprioritize: bool,
) -> Result<(), Fallback> {
    use crate::notifications::AssignmentNote;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (course, assignment) = (msg.course_id, msg.assignment_id);
    let excluded = if note == AssignmentNote::DueDateChanged {
        canvas_db::assignment_slm::participants_with_overridden_due_at(pool, course, assignment).await?
    } else {
        Vec::new()
    };
    let users = canvas_db::notify_store::assignment_participants(pool, course, assignment, &excluded).await?;
    let Some(mut b) = crate::notifications::plan_assignment_override(pool, note, course, root, &users, now).await? else {
        return Ok(());
    };
    if note == AssignmentNote::Created && canvas_db::graphql_wave7::has_active_overrides_for_assignment(pool, assignment).await? {
        let mut due: HashMap<_, _> = canvas_db::modules_rows::effective_due_date_rows(
            pool, course, &[assignment], &users, deprioritize,
        ).await?.into_iter().map(|r| (r.student_id, r.due_at)).collect();
        let mut multiple = std::collections::HashSet::new();
        let mut dates: Vec<_> = adb::overrides_for_assignments(pool, &[assignment], &[]).await?.into_iter()
            .filter(|ov| ov.workflow_state == "active" && !ov.unassign_item)
            .map(|ov| if ov.due_at_overridden { ov.due_at } else { msg.due_at }).collect();
        if store::assignment_visible_to_everyone(pool, assignment).await? {
            dates.push(msg.due_at);
        }
        dates.sort_unstable();
        dates.dedup();
        let admins = canvas_db::notify_store::course_participating_admin_ids(pool, course).await?;
        for &user in &users {
            if admins.contains(&user) {
                if dates.len() > 1 {
                    multiple.insert(user);
                } else if let Some(date) = dates.first() {
                    due.insert(user, *date);
                }
            } else if !due.contains_key(&user) {
                let mut observed: Vec<_> = adb::observed_student_ids(pool, course, user).await?.into_iter()
                    .filter_map(|student| due.get(&student).copied()).collect();
                observed.sort_unstable();
                observed.dedup();
                if observed.len() > 1 {
                    multiple.insert(user);
                } else if let Some(date) = observed.first() {
                    due.insert(user, *date);
                }
            }
        }
        b = b.with_due_by_user(due).with_multiple_dates(multiple);
    }
    b.send(pool, &crate::notifications::base_url(&call.ctx), msg, now).await
}

/// The response's tag is the in-memory one: a blank `external_data` string
/// the request assigned (`JSON.parse` runs only when it is `present?`)
/// prints as given, though the jsonb column saves NULL.
fn echo_blank_external_data(body: &mut Value, ap: &indexmap::IndexMap<String, Param>) {
    let Some(Param::Str(raw)) = ap.get("external_tool_tag_attributes").and_then(|t| t.get("external_data")) else {
        return;
    };
    if !raw.trim().is_empty() {
        return;
    }
    if let Some(Value::Object(tool)) = body.get_mut("external_tool_tag_attributes") {
        tool.insert("external_data".into(), Value::String(raw.clone()));
    }
}

/// The version a create's save makes: the API's insert versions the new
/// record (its timestamps one `Time`); from a topic, the topic's sync save does.
/// Overrides saved with the create record the version then current.
pub(super) async fn write_create_versions(
    pool: &canvas_db::PgPool,
    caller: CreateCaller<'_>,
    asg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    write_create_versions_in(pool, caller, asg_id, None, &[], now).await
}

/// [`write_create_versions`] with times in a non-UTC `Time.zone`.
pub(super) async fn write_create_versions_in(
    pool: &canvas_db::PgPool,
    caller: CreateCaller<'_>,
    asg_id: i64,
    zone: Option<&crate::routes::calendar::tz::CalTz>,
    virtuals: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    write_created_assignment(pool, caller, asg_id, zone, virtuals, now).await?;
    write_created_overrides(pool, asg_id, zone, now).await.map_err(Fallback::after_write)
}

async fn write_created_assignment(
    pool: &canvas_db::PgPool,
    caller: CreateCaller<'_>,
    asg_id: i64,
    zone: Option<&crate::routes::calendar::tz::CalTz>,
    virtuals: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mut attrs = av::load_attrs(pool, asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    for (k, v) in virtuals {
        attrs.set(k, v.clone());
    }
    if let Some(z) = zone {
        attrs.in_zone(&z.iana, |t| z.utc_to_local(t));
    }
    let body = match caller {
        CreateCaller::Rest => attrs.new_record_version_yaml(),
        CreateCaller::Topic { .. } => attrs.version_yaml(&[]),
    };
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, asg_id, &body, now).await?;
    tx.commit().await?;
    Ok(())
}

async fn write_created_overrides(pool: &canvas_db::PgPool, asg_id: i64, zone: Option<&crate::routes::calendar::tz::CalTz>, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    for (id, _) in av::override_stamps(pool, asg_id).await? {
        store::set_override_assignment_version(pool, id, 1).await?;
        let mut o = av::load_override_attrs(pool, id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        if let Some(z) = zone {
            o.in_zone(&z.iana, |t| z.utc_to_local(t));
        }
        let mut tx = pool.begin().await?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", id, &o.new_record_version_yaml(), av::OVERRIDE_KEEP, now).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// `CanvasTime.fancy_midnight` runs only for a changed due/lock time.
/// Keep nanoseconds in memory until the database write.
pub(crate) fn assigned_date(
    zone: &crate::routes::calendar::tz::CalTz,
    mem: Option<chrono::NaiveDateTime>,
    current: Option<chrono::NaiveDateTime>,
    fancy: bool,
) -> Option<chrono::NaiveDateTime> {
    if mem.map(super::micros) == current {
        current
    } else if fancy {
        mem.map(|t| zone.local_to_utc(super::fancy_midnight_mem(zone.utc_to_local(t))))
    } else {
        mem
    }
}

/// The times a save assigned with more than the column's microseconds: the
/// version records them as Ruby held them.
pub(crate) fn precise_times(times: &[(&'static str, Option<chrono::NaiveDateTime>)]) -> Vec<(&'static str, canvas_core::yaml::Value)> {
    times
        .iter()
        .filter_map(|(k, t)| t.filter(|t| super::micros(*t) != *t).map(|t| (*k, av::yaml_time(t))))
        .collect()
}

/// The attributes a REST update's save touched before the rest, which its
/// version lists first: `context_id`, then (`assignments_api#update`'s
/// `track_update_metrics`) `hide_in_gradebook`, then `only_visible_to_overrides`
/// and `due_at`, in the order the update assigned them.
#[derive(Clone, Copy)]
pub(crate) enum RestLead {
    Plain { due_at: bool },
    Api { due_at: bool },
    /// the API update assigned `due_at` before `only_visible_to_overrides`
    ApiDueAssigned,
    /// CalendarEventsApiController calls Assignment#update directly.
    Calendar,
    /// `learning_object_dates#update` with a `due_at`
    DatesDueAssigned,
    /// apply_assignment_parameters reloads the page assignment first.
    ReloadedPage,
}

/// The versions an update's saves create. `UpdateAssignment` from a topic
/// first versions the topic's sync save (when it changes something) and then
/// versions its own changes and override batches. The
/// overrides the update saved record that version and are versioned too.
pub(super) async fn write_update_versions(
    pool: &canvas_db::PgPool,
    caller: UpdateCaller<'_>,
    asg_id: i64,
    pre: &av::AssignmentAttrs,
    pre_overrides: &[(i64, Option<chrono::NaiveDateTime>)],
    rest_lead: RestLead,
    virtuals: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    write_update_versions_in(pool, caller, asg_id, pre, pre_overrides, None, &[], rest_lead, virtuals, now).await
}

/// [`write_update_versions`] with the REST version's times in a non-UTC `Time.zone`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn write_update_versions_in(
    pool: &canvas_db::PgPool,
    caller: UpdateCaller<'_>,
    asg_id: i64,
    pre: &av::AssignmentAttrs,
    pre_overrides: &[(i64, Option<chrono::NaiveDateTime>)],
    zone: Option<&crate::routes::calendar::tz::CalTz>,
    precise: &[(&str, canvas_core::yaml::Value)],
    rest_lead: RestLead,
    virtuals: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::Value as Y;
    let mut post = av::load_attrs(pool, asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    // The main UPDATE only sees its own columns. Changes made through
    // attribute writers (moderation, settings, suppression) dirty the same
    // Active Record save and must also advance updated_at.
    if !post.same_except_updated_at(pre) && post.get("updated_at") == pre.get("updated_at") {
        store::touch_assignment(pool, asg_id, now).await?;
        post.set("updated_at", av::yaml_time(now));
    }
    // virtual attributes the save assigned (`lti_resource_link_*`): in the version,
    // and a change of their own
    let virtual_change = virtuals.iter().any(|(_, v)| *v != Y::Nil);
    for (k, v) in virtuals {
        post.set(k, v.clone());
    }
    let mut tx = pool.begin().await?;
    match caller {
        UpdateCaller::Topic { publish: true, .. } => {
            if !post.same_except_updated_at(pre) {
                av::insert_version(&mut tx, asg_id, &post.version_yaml(&["only_visible_to_overrides", "due_at"]), now).await?;
            }
        }
        UpdateCaller::Topic { rest, override_batch, early_save, .. } => {
            // Without the mutation's initial topic save the description
            // still comes from the persisted discussion until its final sync.
            let final_description = if !early_save && pre.get("description") != post.get("description") {
                let value = post.get("description").cloned().unwrap_or(Y::Nil);
                post.set("description", pre.get("description").cloned().unwrap_or(Y::Nil));
                Some(value)
            } else {
                None
            };
            let mut synced = pre.clone();
            if !rest && matches!(post.get("workflow_state"), Some(Y::Str(ws)) if ws == "unpublished")
                && pre.get("workflow_state") != post.get("workflow_state")
            {
                // GraphQL unpublish! runs before editing the topic's fields.
                synced.set("workflow_state", Y::Str("unpublished".into()));
                synced.set("updated_at", av::yaml_time(now));
                av::insert_version(&mut tx, asg_id, &synced.version_yaml(&[]), now).await?;
            }
            let mut changed = false;
            for k in ["title", "description", "submission_types", "workflow_state"] {
                let v = post.get(k).cloned().unwrap_or(Y::Nil);
                if synced.get(k) != Some(&v) {
                    changed = true;
                    synced.set(k, v);
                }
            }
            if changed {
                synced.set("updated_at", av::yaml_time(now));
                let lead: &[&str] = if rest && pre.get("workflow_state") != post.get("workflow_state") {
                    &["title", "submission_types", "workflow_state", "description", "final_grader_id",
                      "grader_count", "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders",
                      "graders_anonymous_to_graders"]
                } else {
                    &[]
                };
                av::insert_version(&mut tx, asg_id, &synced.version_yaml(lead), now).await?;
            }
            // update_api_assignment_with_overrides saves the parent before
            // the batch, even when the sync already wrote the same values.
            if override_batch || virtual_change || !post.same_except_updated_at(&synced) {
                // REST's `update_api_assignment` writes a new `due_at` first, then
                // `only_visible_to_overrides`
                let due_changed = pre.get("due_at") != post.get("due_at");
                let lead: &[&str] = if rest && due_changed {
                    &["due_at", "only_visible_to_overrides"]
                } else {
                    &["only_visible_to_overrides", "due_at"]
                };
                for (k, v) in precise {
                    post.set(k, v.clone());
                }
                if let Some(z) = zone {
                    post.in_zone(&z.iana, |t| z.utc_to_local(t));
                }
                av::insert_version(&mut tx, asg_id, &post.version_yaml(lead), now).await?;
            }
            if let Some(description) = final_description {
                post.set("description", description);
                let lead = ["only_visible_to_overrides", "due_at"];
                av::insert_version(&mut tx, asg_id, &post.version_yaml(&lead), now).await?;
            }
        }
        UpdateCaller::Rest => {
            if virtual_change || !post.same_except_updated_at(pre) {
                let lead: &[&str] = match rest_lead {
                    // The direct calendar save touches due_at first,
                    // then the validation and before_save attributes.
                    RestLead::Calendar => &[
                        "due_at", "workflow_state", "final_grader_id", "grader_count",
                        "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders",
                        "graders_anonymous_to_graders", "group_category_id", "turnitin_enabled",
                        "vericite_enabled", "anonymous_grading", "moderated_grading", "lti_context_id",
                        "title", "peer_review_count", "peer_reviews", "context_type", "points_possible",
                    ],
                    RestLead::Plain { due_at: true } => &["context_id", "only_visible_to_overrides", "due_at"],
                    RestLead::Plain { due_at: false } => &["context_id", "only_visible_to_overrides"],
                    RestLead::Api { due_at: true } => &["context_id", "hide_in_gradebook", "only_visible_to_overrides", "due_at"],
                    RestLead::Api { due_at: false } => &["context_id", "hide_in_gradebook", "only_visible_to_overrides"],
                    RestLead::ApiDueAssigned => &["context_id", "hide_in_gradebook", "due_at", "only_visible_to_overrides"],
                    RestLead::ReloadedPage => &[],
                    RestLead::DatesDueAssigned => &["context_id", "due_at", "only_visible_to_overrides"],
                };
                let mut out = post.clone();
                for (k, v) in precise {
                    out.set(k, v.clone());
                }
                if let Some(z) = zone {
                    out.in_zone(&z.iana, |t| z.utc_to_local(t));
                }
                av::insert_version(&mut tx, asg_id, &out.version_yaml(lead), now).await?;
            }
        }
    }
    tx.commit().await?;
    let version = av::max_version_number(pool, "Assignment", asg_id).await?;
    for (id, stamp) in av::override_stamps(pool, asg_id).await? {
        let before = pre_overrides.iter().find(|(pid, _)| *pid == id);
        if before.is_some_and(|(_, s)| *s == stamp) {
            continue;
        }
        store::set_override_assignment_version(pool, id, version).await?;
        let mut attrs = av::load_override_attrs(pool, id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        if let Some(z) = zone {
            attrs.in_zone(&z.iana, |t| z.utc_to_local(t));
        }
        let body = if before.is_none() {
            attrs.new_record_version_yaml()
        } else if matches!(caller, UpdateCaller::Topic { rest: false, .. })
            && matches!(attrs.get("workflow_state"), Some(Y::Str(state)) if state == "active")
        {
            attrs.version_yaml(&[
                "assignment_id", "set_id", "set_type", "title", "due_at_overridden", "due_at",
                "all_day", "all_day_date", "unlock_at_overridden", "unlock_at", "lock_at_overridden",
                "lock_at", "workflow_state", "assignment_version", "quiz_id",
            ])
        } else {
            // `destroy`'s save; `set_title_if_needed` writes `title = set.name` for a set
            let adhoc = matches!(attrs.get("set_type"), Some(canvas_core::yaml::Value::Str(t)) if t == "ADHOC");
            let mut lead = vec!["assignment_id", "workflow_state", "assignment_version", "quiz_id"];
            if !adhoc && !matches!(attrs.get("set_id"), None | Some(canvas_core::yaml::Value::Nil)) {
                lead.push("title");
            }
            attrs.version_yaml(&lead)
        };
        let mut tx = pool.begin().await?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", id, &body, av::OVERRIDE_KEEP, now).await?;
        tx.commit().await?;
    }
    Ok(())
}

pub(super) async fn destroy_action_inner(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    destroy_action(call, raw_course, raw_asg, lang).await
}

async fn destroy_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_delete = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "delete"))
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }
    let asg_mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
    if crate::master_courses::is_editing_restricted(
        pool,
        asg_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::Assignment,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    super::destroy::destroy_cascade(&call, &course, &existing, asg_id, now).await?;
    let body = serialize_assignment(&call, course.id, asg_id, true, false).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

/// `AbstractAssignment#destroy` for an assignment with nothing linked to
/// cascade: the deleted save and its version (`version_lead` first: what the
/// caller's load touched), `mark_module_progressions_outdated`, the embeddings,
/// `refresh_course_content_participation_counts`, and the score recompute.
pub(crate) async fn destroy_assignment_saves(
    call: &Call,
    course_id: i64,
    _root_account_id: i64,
    asg_id: i64,
    group_id: Option<i64>,
    version_lead: &[&str],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    destroy_row_saves(pool, call.ctx.app.test_mode, course_id, asg_id, group_id, version_lead, None, now).await
}

/// [`destroy_assignment_saves`] when the grading rubric's
/// `update_assignment_points` folded its points into the deleted save
/// (already written with the row): that save also regrades and resaves the
/// submissions ([`points_changed_on_destroy`]).
pub(super) async fn destroy_assignment_saves_folded(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    group_id: Option<i64>,
    version_lead: &[&str],
    points_before: Option<f64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    destroy_row_saves(pool, call.ctx.app.test_mode, course_id, asg_id, group_id, version_lead, Some((call, points_before)), now).await
}

/// An uncoupled first line item owns the assignment's destroy. Loading
/// through the line item changes the leading attributes of its version.
pub(crate) async fn destroy_for_line_item(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let existing = store::assignment_meta(pool, course_id, asg_id, true).await?.ok_or(Fallback::NOT_FOUND)?;
    let course = canvas_db::serializer_rows::courses(pool, &[course_id]).await?.pop().ok_or(Fallback::NOT_FOUND)?;
    let plan = super::DestroyPlan::plan(call, course_id, &existing, asg_id, None).await?;
    let lead = [
        "workflow_state",
        "id",
        "final_grader_id",
        "grader_count",
        "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
    ];
    let lead: &[&str] = if store::assignment_has_active_rubric_association(pool, asg_id).await? {
        &["workflow_state", "id", "updated_at"]
    } else {
        &lead
    };
    plan.apply(call, &course, &existing, asg_id, Some(lead), false, now).await
}

async fn destroy_row_saves(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    course_id: i64,
    asg_id: i64,
    group_id: Option<i64>,
    version_lead: &[&str],
    fold: Option<(&Call, Option<f64>)>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let has_students = store::course_has_student_enrollments(pool, course_id).await?;
    // fail before writing if the row can't be versioned
    let before = av::load_attrs(pool, asg_id).await?;
    if before.get("workflow_state").and_then(canvas_core::yaml::Value::as_str) == Some("deleted") && fold.is_none() {
        // A repeated destroy still touches the group and refreshes course counts.
        store::touch_assignment_group_of(pool, asg_id, now).await?;
        return super::refresh_participation_counts(pool, course_id, 1, now).await.map_err(Fallback::after_write);
    }

    // `destroy` saves the row deleted; its overrides stay as they are
    canvas_db::assignments_submittable::soft_delete_assignment_row(pool, asg_id, group_id, now).await?;
    if let Some((asg_mid, asg_sub_types)) = store::assignment_blueprint_meta(pool, asg_id).await? {
        if canvas_db::master_courses::is_child_content(asg_mid.as_deref()) {
            let (target_type, target_id) =
                canvas_db::master_courses::find_assignment_submittable(
                    pool,
                    asg_id,
                    asg_sub_types.as_deref(),
                )
                .await?
                .unwrap_or(("Assignment", asg_id));
            canvas_db::master_courses::mark_downstream_changes(
                pool,
                target_type,
                target_id,
                canvas_db::master_courses::RestrictedModel::Assignment,
                &["workflow_state"],
                true,
                now,
            )
            .await?;
        }
    }
    let post = av::load_attrs(pool, asg_id).await.map_err(crate::api::Fallback::after_write)?;
    let mut tx = pool.begin().await?;
    av::insert_version(&mut tx, asg_id, &post.version_yaml(version_lead), now).await?;
    tx.commit().await?;
    // the workflow change: `mark_module_progressions_outdated`
    store::mark_course_progressions_outdated(pool, course_id).await?;
    store::delete_assignment_embeddings(pool, asg_id).await?;
    // the folded save's after_save regrade and resave, before `destroy` goes on
    let regraded = match fold {
        Some((call, points_before)) => {
            points_changed_on_destroy(call, course_id, asg_id, points_before, now).await.map_err(Fallback::after_write)?
        }
        None => false,
    };
    super::refresh_participation_counts(pool, course_id, 1, now).await?;
    // `ScheduledSmartAlert.where(context_type: "Assignment", ...)` (the literal, so a
    // SubAssignment's own reminder stays) and its overrides' reminders
    canvas_db::assignments_submittable::delete_destroyed_assignment_alerts(pool, asg_id).await?;
    // submissions stay: the lifecycle job removes them later; the scores are
    // recomputed after the save's commit (`update_grades_if_details_changed`),
    // so the inline statistics see the new scores; after a regrade the
    // recompute is the folded save's, inside its transaction
    if has_students {
        let from = if regraded { super::RecomputeFrom::AfterSave } else { super::RecomputeFrom::Controller };
        super::recompute_student_scores(test_mode, pool, course_id, from, now).await?;
    }
    Ok(())
}

const ALLOWED_ATTEMPT_SUB_TYPES: &[&str] = &["online_upload", "online_url", "online_text_entry"];

async fn create_extensions_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_create = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "create"))
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let Some(Param::List(items)) = call.params.value("assignment_extensions") else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_request", "message": "missing required key :assignment_extensions" }),
        ));
    };

    let mut ext_map: HashMap<i64, &Param> = HashMap::new();
    let mut user_ids: Vec<i64> = Vec::new();
    for item in items {
        let Param::Hash(h) = item else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": ":assignment_extensions must be in this format: { user_id: 1, extra_attempts: 2 }" }] }),
            ));
        };
        if !h.contains_key("user_id") || !h.contains_key("extra_attempts") {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": ":assignment_extensions must be in this format: { user_id: 1, extra_attempts: 2 }" }] }),
            ));
        }
        let Some(uid) = h.get("user_id").and_then(Param::text).and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        if !ext_map.contains_key(&uid) {
            user_ids.push(uid);
        }
        ext_map.insert(uid, &h["extra_attempts"]);
    }

    let subs = store::submissions_for_extensions(pool, course.id, asg_id, &user_ids).await?;
    let allows_extra = existing
        .submission_types
        .as_deref()
        .unwrap_or("")
        .split(',')
        .any(|t| ALLOWED_ATTEMPT_SUB_TYPES.contains(&t));

    let mut updates: Vec<(i64, Option<i32>)> = Vec::with_capacity(subs.len());
    let mut out_items: Vec<Value> = Vec::with_capacity(subs.len());
    let mut errors: Vec<Value> = Vec::new();

    for sub in &subs {
        let raw_val = ext_map[&sub.user_id];
        let mut sub_errs: Vec<String> = Vec::new();
        let parsed: Option<i32> = match raw_val {
            Param::Null => None,
            p => match p.text() {
                None | Some("") => None,
                Some(s) => match s.trim().parse::<i32>() {
                    Ok(n) => {
                        if n < 0 {
                            sub_errs.push("Extra attempts must be greater than or equal to 0".into());
                        }
                        Some(n)
                    }
                    Err(_) => {
                        sub_errs.push("Extra attempts is not a number".into());
                        None
                    }
                },
            },
        };
        if parsed != sub.extra_attempts && !allows_extra {
            sub_errs.push(
                "Extra attempts can only be set on submissions for an assignment with a type of online_upload, online_url, or online_text_entry".into(),
            );
        }
        if !sub_errs.is_empty() {
            errors.push(json!({ "user_id": sub.user_id, "errors": sub_errs }));
        } else {
            updates.push((sub.id, parsed));
            out_items.push(json!({ "user_id": sub.user_id, "extra_attempts": parsed }));
        }
    }

    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    store::update_submissions_extra_attempts(pool, &updates, now).await?;
    Ok(call.json(json!({ "assignment_extensions": out_items })))
}

/// `process_incoming_html_content(description)`, then `sanitize_field :description`.
pub(super) async fn incoming_description(call: &Call, raw: &str) -> Result<String, Fallback> {
    let html = crate::user_content::process_incoming(&crate::user_content::Req::from(call), raw).await?;
    crate::user_content::sanitize(&html)
}

/// `AssignmentUtil.in_date_range?` failing for `due_date_ok?`: dates compare
/// to the minute (`due_date_compare_value`), and only a set due date is checked.
pub(crate) fn due_outside_availability(
    due: Option<chrono::NaiveDateTime>,
    unlock: Option<chrono::NaiveDateTime>,
    lock: Option<chrono::NaiveDateTime>,
) -> bool {
    let minute = |t: chrono::NaiveDateTime| t.and_utc().timestamp().div_euclid(60);
    let Some(d) = due.map(minute) else { return false };
    unlock.map(minute).is_some_and(|u| d < u) || lock.map(minute).is_some_and(|l| d > l)
}

/// The 400 body for `due_date_ok?`'s error; an update's `save!` also adds
/// `invalid_record`.
pub(super) fn due_at_range_errors(update: bool) -> Value {
    let mut errors = ModelErrors::default();
    errors.add(Check::DueDate, "must be between availability dates", None);
    errors.render(update)
}

/// The `Assignment` validations Rust models, in the order Rails declares them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Check {
    DueDate,
    Unpublish,
    Turnitin,
    Vericite,
    AnonymousGrading,
    AnonymousBase,
    PointsPossible,
    ModeratedGrading,
    TitleLength,
    AnnotationAttachment,
    AnnotationGroup,
    AllowedExtensions,
    AllowedAttempts,
    SisSourceId,
    GraderCount,
    GraderSection,
    FinalGrader,
    TitlePresence,
    FrozenAttr(&'static str),
    GradingType,
    HideInGradebook,
    NewQuizzesType,
    PeerReviews,
    PeerReviewCount,
}

impl Check {
    /// The attribute, and `human_attribute_name` for the full message.
    fn attribute(self) -> (&'static str, &'static str) {
        match self {
            Check::DueDate => ("due_at", "Due at"),
            Check::Unpublish => ("workflow_state", "Workflow state"),
            Check::Turnitin => ("turnitin_enabled", "Turnitin enabled"),
            Check::Vericite => ("vericite_enabled", "Vericite enabled"),
            Check::AnonymousGrading => ("anonymous_grading", "Anonymous grading"),
            Check::AnonymousBase => ("base", ""),
            Check::PointsPossible => ("points_possible", "Points possible"),
            Check::ModeratedGrading => ("moderated_grading", "Moderated grading"),
            Check::TitleLength | Check::TitlePresence => ("title", "Title"),
            Check::AnnotationAttachment => ("annotatable_attachment_id", "Annotatable attachment"),
            Check::AnnotationGroup => ("group_category_id", "Group category"),
            Check::AllowedExtensions => ("allowed_extensions", "Allowed extensions"),
            Check::AllowedAttempts => ("allowed_attempts", "Allowed attempts"),
            Check::SisSourceId => ("sis_source_id", "Sis source"),
            Check::GraderCount => ("grader_count", "Grader count"),
            Check::GraderSection => ("grader_section", "Grader section"),
            Check::FinalGrader => ("final_grader", "Final grader"),
            Check::FrozenAttr(a) => (a, a),
            Check::GradingType => ("grading_type", "Grading type"),
            Check::HideInGradebook => ("hide_in_gradebook", "Hide in gradebook"),
            Check::NewQuizzesType => ("new_quizzes_type", "New quizzes type"),
            Check::PeerReviews => ("peer_reviews", "Peer reviews"),
            Check::PeerReviewCount => ("peer_review_count", "Peer review count"),
        }
    }
}

/// `assignment.errors` after a failed validation.
#[derive(Default)]
pub(super) struct ModelErrors(Vec<(Check, std::borrow::Cow<'static, str>, std::borrow::Cow<'static, str>)>);

impl ModelErrors {
    /// `errors.add`; `kind` is the error type, else the message is.
    pub(super) fn add(&mut self, check: Check, message: &'static str, kind: Option<&'static str>) {
        self.0.push((
            check,
            std::borrow::Cow::Borrowed(message),
            std::borrow::Cow::Borrowed(kind.unwrap_or(message)),
        ));
    }

    pub(super) fn add_owned(&mut self, check: Check, message: String, kind: Option<String>) {
        let k = kind.unwrap_or_else(|| message.clone());
        self.0.push((check, std::borrow::Cow::Owned(message), std::borrow::Cow::Owned(k)));
    }

    fn annotation_group(&mut self, types: &str, group: Option<i64>) {
        if group.is_some() && types.contains("student_annotation") {
            self.add(
                Check::AnnotationAttachment,
                "must be blank when group_category_id is present",
                None,
            );
            self.add(
                Check::AnnotationGroup,
                "must be blank when annotatable_attachment_id is present",
                None,
            );
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `render json: assignment.errors`; `save!`'s `RecordInvalid` adds
    /// `invalid_record` with the full messages.
    pub(super) fn render(mut self, invalid_record: bool) -> Value {
        self.0.sort_by_key(|e| e.0);
        let mut errors = serde_json::Map::new();
        for (check, message, kind) in &self.0 {
            let (attr, _) = check.attribute();
            let list = errors.entry(attr).or_insert_with(|| json!([]));
            if let Value::Array(list) = list {
                list.push(json!({ "attribute": attr, "message": message, "type": kind }));
            }
        }
        if invalid_record {
            let full: Vec<String> = self
                .0
                .iter()
                .map(|(check, message, _)| {
                    let (_, human) = check.attribute();
                    if human.is_empty() {
                        message.to_string()
                    } else {
                        format!("{human} {message}")
                    }
                })
                .collect();
            let inv = format!("Validation failed: {}", full.join(", "));
            errors.insert("invalid_record".into(), json!([{ "attribute": "invalid_record", "message": inv, "type": inv }]));
        }
        // `AssignmentsApiController#render_create_or_update_result`: renames `workflow_state` key to `published`
        if let Some(ws) = errors.remove("workflow_state") {
            errors.insert("published".into(), ws);
        }
        json!({ "errors": errors })
    }

    /// `positive_points_possible?` and `reasonable_points_possible?`: on a
    /// change, by `to_i`; an ungradeable assignment has its points cleared.
    pub(super) fn points(&mut self, new: Option<f64>, old: Option<f64>, gradeable: bool) {
        let Some(v) = new.filter(|_| gradeable && new != old) else { return };
        if v.trunc() < 0.0 {
            self.add(Check::PointsPossible, "The value of possible points for this assignment must be zero or greater.", None);
        }
        if v.trunc() >= 1_000_000_000.0 {
            self.add(Check::PointsPossible, "The value of possible points for this assignment cannot exceed 999999999.", None);
        }
    }

    /// `hide_in_gradebook`'s comparison and inclusion validations.
    pub(super) fn hide_in_gradebook(&mut self, hide: bool, omit: bool, points: Option<f64>) {
        if hide && !omit {
            self.add(Check::HideInGradebook, "must be equal to false", Some("equal_to"));
        }
        if hide && points.is_some_and(|p| p > 0.0) {
            self.add(Check::HideInGradebook, "is not included in the list", Some("inclusion"));
        }
    }

    pub(super) fn allowed_attempts(&mut self) {
        self.add(Check::AllowedAttempts, "must be greater than 0", Some("greater_than"));
    }

    pub(super) fn allowed_attempts_not_a_number(&mut self) {
        self.add(Check::AllowedAttempts, "is not a number", Some("not_a_number"));
    }

    pub(super) fn allowed_extensions_too_long(&mut self) {
        self.add(Check::AllowedExtensions, "Value too long, allowed length is 255", None);
    }

    pub(super) fn grading_type(&mut self) {
        self.add(Check::GradingType, "is not included in the list", Some("inclusion"));
    }

    pub(super) fn title_blank(&mut self) {
        self.add(Check::TitlePresence, "can't be blank", Some("blank"));
    }

    pub(super) fn title_too_long(&mut self) {
        self.add(Check::TitleLength, "The title cannot be longer than 255 characters", None);
    }

    pub(super) fn title_too_long_max(&mut self, max_len: usize) {
        self.add_owned(
            Check::TitleLength,
            format!("The title cannot be longer than {max_len} characters"),
            None,
        );
    }

    pub(super) fn new_quizzes_type(&mut self) {
        self.add(
            Check::NewQuizzesType,
            "is not a valid new quizzes type. Valid values are: graded_quiz, graded_survey, ungraded_survey",
            None,
        );
    }
}

fn render_new_quiz(body: &mut Value) {
    // the response is the in-memory assignment: `update_submittable` saved the
    // quiz without setting `assignment.quiz`, so `quiz?` is false
    if let Some(obj) = body.as_object_mut() {
        obj.remove("quiz_id");
        obj.remove("anonymous_submissions");
        obj.insert("is_quiz_assignment".into(), json!(false));
        obj.insert("can_duplicate".into(), json!(true));
        if let Some(url) = obj.get("html_url").and_then(Value::as_str).map(|u| format!("{u}/submissions?zip=1")) {
            obj.insert("submissions_download_url".into(), json!(url));
        }
    }
}

/// update_submittable saves a newly built quiz on both creates and conversions.
async fn save_new_quiz(
    pool: &canvas_db::PgPool,
    q: &canvas_db::assignments_submittable::NewQuiz<'_>,
    overrides: bool,
) -> Result<(), Fallback> {
    let quiz_id = canvas_db::assignments_submittable::insert_quiz_for_assignment(pool, q).await?;
    canvas_db::quiz_versions::after_save(pool, None, quiz_id, q.now).await?;
    if overrides {
        // New overrides are versioned once, after both records exist.
        let version = av::max_version_number(pool, "Assignment", q.assignment_id).await?;
        canvas_db::quizzes_store::link_quiz_overrides(pool, quiz_id, Some(q.assignment_id), 1, Some(version), q.now).await?;
    }
    Ok(())
}

/// The topic built by update_submittable when the assignment has no
/// discussion yet. Its own save is marked saved_by: :assignment.
struct NewTopic {
    threaded: bool,
    associations: crate::user_content::Associations,
}

impl NewTopic {
    async fn plan(call: &Call, course: &canvas_db::serializer_rows::Course, message: Option<&str>) -> Result<Self, Fallback> {
        let threaded = course_feature_enabled(call, course.id, "react_discussions_post").await?;
        let associations = plan_html_associations(call, "DiscussionTopic", message, None, course.id, course.root_account_id).await?;
        Ok(Self { threaded, associations })
    }

    async fn save(
        self, call: &Call, course: &canvas_db::serializer_rows::Course, assignment_id: i64,
        title: &str, message: Option<&str>, published: bool, now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        use canvas_db::discussions_store as topics;
        use crate::routes::discussions::{ResolvedContext, topic_stream};

        let pool = call.ctx.app.db.default_pool();
        let id = topics::insert_discussion_topic(pool, &topics::CreateTopicInput {
            context_type: "Course",
            context_id: course.id,
            root_account_id: course.root_account_id,
            user_id: call.ctx.user_id().expect("require_user"),
            title,
            message,
            workflow_state: if published { "active" } else { "unpublished" },
            discussion_type: if self.threaded { "threaded" } else { "not_threaded" },
            delayed_post_at: None,
            lock_at: None,
            todo_date: None,
            podcast_enabled: false,
            podcast_has_student_posts: false,
            require_initial_post: false,
            pinned: false,
            position: None,
            locked: false,
            allow_rating: false,
            only_graders_can_rate: false,
            sort_by_rating: false,
            sort_order: "desc",
            sort_order_locked: false,
            expanded: false,
            expanded_locked: false,
            anonymous_state: None,
            is_section_specific: false,
            section_ids: &[],
            group_category_id: None,
            is_announcement: false,
            announcement_participant_ids: &[],
            now,
        }).await?;
        topics::link_topic_assignment(pool, id, assignment_id, now).await?;
        self.associations.apply(&crate::user_content::Req::from(call), id).await.map_err(Fallback::after_write)?;
        if published {
            let topic = canvas_db::graphql_discussions::find_topic(pool, id).await?.ok_or(Fallback::AFTER_WRITE)?;
            let ctx = ResolvedContext::Course(course.clone());
            let users = topic_stream::participants_with_visibility(pool, &ctx, &topic, now).await.map_err(Fallback::after_write)?;
            topic_stream::upsert_topic_stream_item_as(
                pool, &ctx, id, &users, now, crate::routes::graphql::StreamTimes::Loaded, None,
            ).await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }
}

/// `LinkedAttachmentHandler` for an assignment's `description`.
pub(super) async fn plan_description_associations(
    call: &Call,
    description: Option<&str>,
    id: Option<i64>,
    course_id: i64,
    root_account_id: i64,
) -> Result<crate::user_content::Associations, Fallback> {
    plan_html_associations(call, "Assignment", description, id, course_id, root_account_id).await
}

async fn plan_html_associations(
    call: &Call,
    class: &str,
    description: Option<&str>,
    id: Option<i64>,
    course_id: i64,
    root_account_id: i64,
) -> Result<crate::user_content::Associations, Fallback> {
    let owner = crate::user_content::Owner {
        class,
        id,
        context: Some(("Course", course_id)),
        root_account_id: Some(root_account_id),
        concern: None,
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    crate::user_content::plan_associations(&crate::user_content::Req::from(call), description, &owner, me).await
}

/// The response's `api_user_content(description)`, run before the write so a
/// fallback can't follow it (the real render uses the saved id's location).
async fn check_description_renders(call: &Call, description: Option<&str>, course_id: i64) -> Result<(), Fallback> {
    let Some(d) = description.filter(|d| d.contains(['<', '>', '&', '\r', '\0'])) else {
        return Ok(());
    };
    let c = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: Some(("courses", course_id)),
        location: Some("assignment_0"),
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        is_public: false,
    };
    crate::user_content::rewrite(call, d, &c).await.map(|_| ())
}

/// What `Exporters::Quizzes2Exporter#assignment_params` copies from the quiz.
pub(crate) struct Quizzes2Assignment<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub quiz_id: i64,
    pub title: &'a str,
    pub points_possible: Option<f64>,
    pub due_at: Option<chrono::NaiveDateTime>,
    pub unlock_at: Option<chrono::NaiveDateTime>,
    pub lock_at: Option<chrono::NaiveDateTime>,
    pub assignment_group_id: i64,
    /// The failed assignment's `position` on a retry; `None` is the group's bottom.
    pub position: Option<i32>,
    pub workflow_state: &'a str,
    /// The `settings` jsonb (`new_quizzes` type and anonymity).
    pub settings_json: &'a str,
}

/// The checks `create_quizzes2_assignment` needs, run before the export writes anything.
pub(crate) struct Quizzes2Prep {
    has_students: bool,
    deprioritize: bool,
    copy_sis: bool,
    tool: Option<store::QuizLtiToolRow>,
}

/// The exporter saves the model directly. Closed-period API checks and
/// the REST default for post_to_sis do not run here.
pub(crate) async fn prepare_quizzes2_assignment(call: &Call, course_id: i64, account_id: i64) -> Result<Quizzes2Prep, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
    let nearest_first: Vec<i64> = chain.iter().rev().map(|c| c.id).collect();
    let tool = store::course_quiz_lti_tool(pool, course_id, &nearest_first).await?;
    let copy_sis = course_feature_enabled(call, course_id, "post_grades").await?
        || store::has_post_grades_lti_tool(pool, course_id, &nearest_first).await?;
    let has_students = store::course_has_student_enrollments(pool, course_id).await?;
    let deprioritize = if has_students && call.ctx.app.test_mode {
        let gscope = GroupScope { courses: vec![CourseId(course_id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(call, &gscope, &CourseworkScope::default()).await?;
        perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?
    } else {
        false
    };
    Ok(Quizzes2Prep { has_students, deprioritize, copy_sis, tool })
}

pub(crate) enum MigratedQuiz {
    Saved { id: i64, resource_link_id: Option<String> },
    InvalidScore,
}

/// `course.assignments.create(params)` from `Quizzes2Exporter#create_assignment`
/// once `prepare_quizzes2_assignment` passed. The model callbacks match a REST
/// create of an unpublished assignment.
pub(crate) async fn create_quizzes2_assignment(call: &Call, prep: &Quizzes2Prep, a: &Quizzes2Assignment<'_>) -> Result<MigratedQuiz, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let position = match a.position {
        Some(p) => p,
        None => store::next_assignment_position(pool, a.assignment_group_id).await?,
    };
    let (all_day, all_day_date) = all_day_interpretation(a.due_at, None, false, None);
    let lti_context_id = super::random_uuid_v4()?;
    let new_id = store::create_assignment(
        pool,
        &store::NewAssignmentRow {
            course_id: a.course_id,
            root_account_id: Some(a.root_account_id),
            assignment_group_id: a.assignment_group_id,
            title: a.title,
            description: None,
            position,
            points_possible: a.points_possible,
            grading_type: "points",
            grading_standard_id: None,
            submission_types: "none",
            workflow_state: a.workflow_state,
            due_at: a.due_at,
            unlock_at: a.unlock_at,
            lock_at: a.lock_at,
            all_day,
            all_day_date,
            only_visible_to_overrides: false,
            omit_from_final_grade: false,
            hide_in_gradebook: false,
            post_to_sis: prep.copy_sis && store::quiz_posts_to_sis(pool, a.quiz_id).await?,
            peer_reviews: false,
            automatic_peer_reviews: false,
            peer_review_count: 0,
            peer_reviews_due_at: None,
            intra_group_peer_reviews: false,
            anonymous_peer_reviews: false,
            group_category_id: None,
            grade_group_students_individually: false,
            allowed_attempts: None,
            allowed_extensions: None,
            important_dates: false,
            sis_source_id: None,
            integration_id: None,
            integration_data: None,
            lti_context_id: &lti_context_id,
            time_zone_edited: a.due_at.map(|_| "UTC"),
            muted: true,
            now,
        },
    )
    .await?;
    store::set_quizzes2_migration_fields(pool, new_id, a.settings_json, a.quiz_id, now).await?;
    store::mark_course_progressions_outdated(pool, a.course_id).await?;
    write_create_versions(pool, CreateCaller::Rest, new_id, now).await?;
    store::create_default_post_policy(pool, a.course_id, new_id, a.root_account_id, now).await?;
    // `workflow_change_refresh_content_partication_counts` skips "migrating"
    if prep.has_students && call.ctx.app.test_mode {
        // `update_cached_due_dates`, outside `with_executing_user`
        super::slm::recompute(
            pool,
            &super::slm::SlmRun {
                course_id: a.course_id,
                root_account_id: a.root_account_id,
                assignment_ids: &[new_id],
                update_grades: true,
                deprioritize_nonactive: prep.deprioritize,
                checkpoints: false,
                executing_user: None,
                late_policy: true,
            },
            now,
        )
        .await?;
    } else if prep.has_students {
        super::enqueue_slm_recompute(
            pool,
            a.course_id,
            vec![new_id],
            false,
            call.ctx.login.as_ref().map(|l| l.user.id),
            "rust:quizzes2#create_assignment",
            now,
        )
        .await?;
    }
    let resource_link_id = if let Some(tool) = &prep.tool {
        // The original create survives when the second save rolls back.
        if tool.lti_version.as_deref() == Some("1.3") && a.points_possible.is_none() {
            return Ok(MigratedQuiz::InvalidScore);
        }
        store::bind_migrating_quiz(pool, new_id).await?;
        let tag = store::insert_assignment_external_tool_tag(
            pool, new_id, tool.id, tool.name.as_deref().unwrap_or("No title"), tool.url.as_deref(),
            Some(a.root_account_id), now,
        ).await?;
        if tool.lti_version.as_deref() == Some("1.3") {
            create_primary_link(pool, new_id, a.root_account_id, tool.id, &lti_context_id, None, now)
                .await.map_err(Fallback::after_write)?;
        }
        if prep.has_students {
            quiz_tag_recompute(call, a.course_id, a.root_account_id, new_id, prep.deprioritize, now).await?;
        }
        let attrs = av::load_attrs(pool, new_id).await?;
        av::insert_version_now(pool, new_id, &attrs.version_yaml(&[]), now).await?;
        Some(crate::routes::lti::crypto::hmac_sha1_hex(&format!("content_tag_{tag}"), encryption_key(call)?))
    } else {
        None
    };
    Ok(MigratedQuiz::Saved { id: new_id, resource_link_id })
}

/// `assignment_json(assignment, user, session)` with the API's defaults.
pub(crate) async fn assignment_api_json(call: &Call, course_id: i64, asg_id: i64) -> Result<Value, Fallback> {
    serialize_assignment(call, course_id, asg_id, true, false).await
}

/// `schedule_do_auto_peer_review_job_if_automatic_peer_review` (an `after_commit`):
/// `delay(run_at: next_auto_peer_review_date, singleton: "assignment:auto_peer_review:<id>")
/// .do_auto_peer_review` while `needs_auto_peer_reviews_scheduled?`.
pub(crate) async fn schedule_auto_peer_review(call: &Call, course_id: i64, asg_id: i64, now: chrono::NaiveDateTime) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(a) = store::find_active_assignment_meta(pool, course_id, asg_id).await? else {
        return Ok(());
    };
    if !(a.peer_reviews && a.automatic_peer_reviews && !a.peer_reviews_assigned) {
        return Ok(());
    }
    // `auto_peer_review_dates.first`: the assign-at date alone, else the base and
    // override due dates in order
    let run_at = match a.peer_reviews_due_at {
        Some(d) => Some(d),
        None => {
            let mut dates = store::active_overridden_due_dates(pool, asg_id).await?;
            if let Some(d) = a.due_at.filter(|_| !a.only_visible_to_overrides) {
                dates.push(d);
            }
            dates.into_iter().min()
        }
    };
    let Some(run_at) = run_at else {
        return Ok(());
    };
    let sender = if call.ctx.app.test_mode {
        canvas_jobs::ruby::Sender::SelfObject
    } else {
        canvas_jobs::ruby::Sender::Bypass
    };
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("Assignment", asg_id, "do_auto_peer_review").sender(sender),
    );
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let opts = canvas_jobs::ruby::RubyOptions {
        run_at: Some(run_at),
        singleton: Some(format!("assignment:auto_peer_review:{asg_id}")),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

/// ContentTag#run_submission_lifecycle_manager_for_quizzes_next refreshes
/// cached_quiz_lti even when the assignment's due dates did not change.
pub(super) async fn quiz_tag_recompute(
    call: &Call, course_id: i64, root_account_id: i64, id: i64, deprioritize_nonactive: bool, now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if call.ctx.app.test_mode {
        super::slm::recompute(call.ctx.app.db.default_pool(), &super::slm::SlmRun {
            course_id,
            root_account_id,
            assignment_ids: &[id],
            update_grades: false,
            deprioritize_nonactive,
            checkpoints: false,
            executing_user: None,
            late_policy: true,
        }, now).await
    } else {
        super::enqueue_slm_recompute(call.ctx.app.db.default_pool(), course_id, vec![id], false, None, "rust:content_tag#quiz_lti", now).await
    }
}
