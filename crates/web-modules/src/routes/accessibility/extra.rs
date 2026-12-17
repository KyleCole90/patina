//! Additional accessibility routes and helpers:
//! - `POST /api/v1/users/{user_id}/educator_accessibility_course_scan`
//! - `GET  /api/v1/users/{user_id}/educator_accessibility_course_statistics`
//! - `POST /courses/{course_id}/accessibility/generate/alt_text`
//! - `POST /courses/{course_id}/accessibility/generate/table_caption`
//! - `POST /courses/{course_id}/accessibility/issues`
//! - `PATCH`/`PUT /courses/{course_id}/accessibility/issues`
//! - `reopen_scan_issues` (`BulkCloseIssuesService#reopen_issues`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::accessibility_scans as db;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Lookup, Target};
use canvas_jobs::queue::{OnConflict, Strand, priority};
use canvas_jobs::ruby::{self as ruby_jobs, RubyValue, Sender};
use canvas_policy::Policy;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use super::{Checked, Extra, Outcome, busted, check, extra, grants_any, iso8601, param_opt_str, rules, scans_json};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::policy_flags::PolicyFlags;

const USER_SCAN_TAG: &str = "user_accessibility_course_scan";
const RESOURCE_SCAN_TAG: &str = "resource_accessibility_scan";
const AI_ALT_TEXT_MAX_IMAGE_SIZE: i64 = 3 * 1024 * 1024;
const MAX_ACCESSIBILITY_SCAN_RESOURCES: usize = 500;

/// Supported image MIME types matching `Attachment.valid_content_types_hash.select { |_, t| t == "image" }`.
const SUPPORTED_IMAGE_TYPES: &[&str] = &[
    "image/bmp",
    "image/gif",
    "image/jpeg",
    "image/pjpeg",
    "image/png",
    "image/svg+xml",
    "image/tiff",
    "image/webp",
    "image/x-icon",
    "image/x-ms-bmp",
    "image/x-png",
    "image/avif",
    "image/heic",
    "image/heif",
];

// ---------------------------------------------------------------------------
// 1. Resource scan reopen (`close: false`)
// ---------------------------------------------------------------------------

pub(super) async fn reopen_scan_issues(call: &Call, c: &Checked<'_>, scan: &db::Scan) -> Outcome {
    let pool = c.env.pool;
    let now = call.ctx.clock.now_naive();
    let Some(meta) = db::load_scan_resource_meta(pool, scan).await? else {
        return Ok(call.error(
            ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": "Resource not found" })),
        ));
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby_jobs::shard_id_from_default(shard);
    let global = |id: i64| canvas_db::shards::global_id(shard, id);
    let acct_id = match &c.account.kind {
        canvas_flags::Kind::Account { account, .. } => account.id,
        _ => call.ctx.domain_root_account.id,
    };
    let singleton = format!("{RESOURCE_SCAN_TAG}_{}_{}", global(meta.resource_id), meta.singleton_type);
    let opts = ruby_jobs::RubyOptions {
        queue: ruby_jobs::CANVAS_QUEUE.into(),
        priority: priority::LOW,
        strand: Strand::N(RESOURCE_SCAN_TAG.into(), Some(global(acct_id).to_string())),
        singleton: Some(singleton),
        on_conflict: Some(OnConflict::UseEarliest),
        shard_id,
        ..Default::default()
    };

    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    db::reopen_scan_to_queued(&mut tx, scan.id, &meta, now).await?;
    let pm = ruby_jobs::PerformableMethod {
        object: ruby_jobs::Target::Object {
            class: "Accessibility::ResourceScannerService".into(),
            ivars: vec![(
                RubyValue::Str("resource".into()),
                RubyValue::ActiveRecord {
                    class: meta.ar_class.into(),
                    id: meta.resource_id,
                },
            )],
        },
        method: "scan_resource".into(),
        args: vec![],
        kwargs: vec![(
            "scan".into(),
            RubyValue::ActiveRecord {
                class: "AccessibilityResourceScan".into(),
                id: scan.id,
            },
        )],
        sender: Sender::SelfObject,
        fail_cb: None,
        permanent_fail_cb: None,
    };
    ruby_jobs::enqueue(&mut *tx, &ruby_jobs::RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await?;

    let updated = db::scan_by_id(pool, scan.id).await?.ok_or(Fallback::AFTER_WRITE)?;
    let mut out = scans_json(pool, std::slice::from_ref(&updated))
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    Ok(call.json(out.remove(0)))
}

// ---------------------------------------------------------------------------
// 2. Educator accessibility course scan & statistics API
// ---------------------------------------------------------------------------

async fn educator_api_check<'a>(
    call: &'a Call,
    raw_user_id: &str,
) -> Result<Result<(i64, Env<'a>, Target, Option<Target>), Response>, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let root_id = call.ctx.domain_root_account.id;
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let root_target = Target::load(&env, ContextRef::Account(root_id))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let sa_target = match site_admin_id {
        Some(sa) => Target::load(&env, ContextRef::Account(sa)).await?,
        None => None,
    };
    let ed_dash = env.feature_enabled(&root_target, "educator_dashboard").await?;
    let acct_stats = match &sa_target {
        Some(sa) => {
            env.feature_enabled(sa, "a11y_checker_account_statistics").await?
                && (env.feature_enabled(&root_target, "a11y_checker").await?
                    || env.feature_enabled(sa, "a11y_checker_ga2_features").await?)
        }
        None => false,
    };
    if !(ed_dash && acct_stats) {
        return Ok(Err(call.error(ApiError::Unauthorized)));
    }
    let target_uid = if raw_user_id == "self" {
        me
    } else {
        match crate::api::find::user_id(pool, root_id, Some(me), raw_user_id).await? {
            Some(id) => id,
            None => return Ok(Err(call.error(ApiError::NotFound))),
        }
    };
    if target_uid != me {
        return Ok(Err(call.error(ApiError::Unauthorized)));
    }
    Ok(Ok((me, env, root_target, sa_target)))
}

fn render_progress_value(p: &canvas_jobs::progress::Progress, origin: &str) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("context_id".into(), json!(p.context_id));
    m.insert("context_type".into(), json!(p.context_type));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("tag".into(), json!(p.tag));
    m.insert("completion".into(), json!(p.completion));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("created_at".into(), json!(iso8601(p.created_at)));
    m.insert("updated_at".into(), json!(iso8601(p.updated_at)));
    m.insert("message".into(), json!(p.message));
    m.insert("url".into(), json!(format!("{origin}/api/v1/progress/{}", p.id)));
    Value::Object(m)
}

/// `POST /api/v1/users/{user_id}/educator_accessibility_course_scan`
pub(super) async fn educator_course_scan_create(
    State(app): State<AppState>,
    Path(raw_user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let (me, env, _, _) = match educator_api_check(&call, &raw_user_id).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let pool = env.pool;
        let courses = db::user_educator_course_ids(pool, me).await?;
        if courses.is_empty() {
            return Ok(call.error(ApiError::Unauthorized));
        }
        let mut conn = pool.acquire().await.map_err(crate::api::raised::db_err)?;
        if let Some(existing) = canvas_jobs::progress::last(&mut *conn, USER_SCAN_TAG, "User", me)
            .await
            .map_err(crate::api::raised::db_err)?
            .filter(|p| p.pending() && p.user_id == Some(me))
        {
            return Ok(call.json(render_progress_value(&existing, &call.origin)));
        }
        let now = call.ctx.clock.now_naive();
        let root_id = call.ctx.domain_root_account.id;
        let shard = canvas_db::default_shard_id(pool).await?;
        let global = |id: i64| canvas_db::shards::global_id(shard, id);
        let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
        let progress = canvas_jobs::progress::create(&mut *tx, USER_SCAN_TAG, "User", me, Some(me), now).await?;
        let mut opts = ruby_jobs::progress_job_options(ruby_jobs::shard_id_from_default(shard));
        opts.strand = Strand::N(USER_SCAN_TAG.into(), Some(global(root_id).to_string()));
        opts.singleton = Some(format!("{USER_SCAN_TAG}_{}", global(me)));
        opts.on_conflict = Some(OnConflict::Overwrite);
        ruby_jobs::progress_process_job(
            &mut *tx,
            &progress,
            ruby_jobs::Target::Class("Accessibility::UserCourseScanService".into()),
            "perform_scan",
            vec![RubyValue::Int(me), RubyValue::Int(root_id)],
            vec![],
            opts,
            false,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        tx.commit().await?;
        Ok(call.json(render_progress_value(&progress, &call.origin)))
    })
    .await
}

/// `GET /api/v1/users/{user_id}/educator_accessibility_course_statistics`
pub(super) async fn educator_course_statistics_index(
    State(app): State<AppState>,
    Path(raw_user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| async move {
        let (me, env, root_target, _) = match educator_api_check(&call, &raw_user_id).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let pool = env.pool;
        let courses = db::user_educator_course_ids(pool, me).await?;
        if courses.is_empty() {
            return Ok(call.error(ApiError::Unauthorized));
        }
        let ga1 = env.feature_enabled(&root_target, "a11y_checker_ga1").await?;
        let eligible_ids: Vec<i64> = if ga1 {
            courses.into_iter().map(|(cid, _)| cid).collect()
        } else {
            let mut out = Vec::new();
            for (cid, aid) in courses {
                let Some(acct) = Target::load(&env, ContextRef::Account(aid)).await? else {
                    continue;
                };
                if env.feature_enabled(&acct, "a11y_checker_ga1").await? {
                    out.push(cid);
                    continue;
                }
                if env.feature_enabled(&acct, "a11y_checker").await? {
                    if let Some(ct) = Target::load(&env, ContextRef::Course(cid)).await? {
                        if env.lookup(&ct, "a11y_checker_eap", Lookup::default()).await?.is_some()
                            && env.feature_enabled(&ct, "a11y_checker_eap").await?
                        {
                            out.push(cid);
                        }
                    }
                }
            }
            out
        };

        let total = db::count_educator_course_statistics(pool, &eligible_ids).await?;
        let page = Page::from_params(&call.params, total as usize).ok_or(Fallback::INVALID_PAGE)?;
        let rows = if page.current > page.last() || total == 0 {
            Vec::new()
        } else {
            let range = page.range();
            db::list_educator_course_statistics(pool, &eligible_ids, page.per_page, range.start as i64).await?
        };
        let items: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                let mut m = Map::new();
                m.insert("id".into(), json!(r.id));
                m.insert("course_id".into(), json!(r.course_id));
                m.insert("active_issue_count".into(), json!(r.active_issue_count));
                m.insert("resolved_issue_count".into(), json!(r.resolved_issue_count));
                m.insert("workflow_state".into(), json!(r.workflow_state));
                m.insert("created_at".into(), json!(iso8601(r.created_at)));
                m.insert("updated_at".into(), json!(iso8601(r.updated_at)));
                m.insert("closed_issue_count".into(), json!(r.closed_issue_count));
                m.insert("course_name".into(), json!(r.course_name));
                m.insert("course_code".into(), json!(r.course_code));
                m.insert("published".into(), json!(r.course_workflow_state == "available"));
                Value::Object(m)
            })
            .collect();
        let base = format!("{}/api/v1/users/{me}/educator_accessibility_course_statistics", call.origin);
        let link = page.link_header(&base, &call.params);
        Ok(api::with_link(call.json(Value::Array(items)), &link))
    })
    .await
}

// ---------------------------------------------------------------------------
// 3. `Accessibility::GenerateController` (`alt_text` and `table_caption`)
// ---------------------------------------------------------------------------

async fn ai_feature_enabled(c: &Checked<'_>, feature: &str) -> Result<bool, Fallback> {
    let Some(sa) = &c.site_admin else {
        return Ok(false);
    };
    let root_id = match &c.account.kind {
        canvas_flags::Kind::Account { account, .. } => account.root_account_id.filter(|&r| r != 0).unwrap_or(account.id),
        _ => return Ok(false),
    };
    let Some(root) = Target::load(&c.env, ContextRef::Account(root_id)).await? else {
        return Ok(false);
    };
    Ok(c.env.feature_enabled(sa, feature).await?
        && c.env.feature_enabled(&root, "a11y_checker_ignite_ai").await?
        && (c.env.feature_enabled(&c.account, "a11y_checker").await?
            || c.env.feature_enabled(sa, "a11y_checker_ai_features").await?))
}

async fn load_generate_html(c: &Checked<'_>, content_type: &str, content_id: i64) -> Result<Option<String>, Fallback> {
    let res = match content_type {
        "Page" => db::load_wiki_page(c.env.pool, content_id, Some(c.course)).await?,
        "Assignment" => db::load_assignment(c.env.pool, content_id, Some(c.course)).await?,
        "DiscussionTopic" | "Announcement" => db::load_discussion_topic(c.env.pool, content_id, Some(c.course)).await?,
        "Syllabus" => db::load_syllabus(c.env.pool, c.course).await?,
        _ => return Ok(None),
    };
    Ok(res.and_then(|r| r.html).filter(|h| !h.trim().is_empty()))
}

fn extract_file_id_from_src(src: &str) -> Option<i64> {
    if src.starts_with("//") {
        return None;
    }
    let idx = src.find("/files/")?;
    let rest = &src[idx + 7..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let after = &rest[digits.len()..];
    if after.is_empty() || after.starts_with('/') || after.starts_with('?') {
        digits.parse::<i64>().ok()
    } else {
        None
    }
}

fn find_attr_in_fragment(html: &str, attr: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let pos = lower.find(&needle)?;
    let rest = &html[pos + needle.len()..];
    let mut chars = rest.chars();
    let quote = chars.next()?;
    if quote == '"' || quote == '\'' {
        let end = rest[1..].find(quote)?;
        Some(rest[1..1 + end].to_string())
    } else {
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// `POST /courses/{course_id}/accessibility/generate/table_caption`
pub(super) async fn generate_table_caption(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, generate_table_caption_action(call, x))).await
}

async fn generate_table_caption_action(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    if !ai_feature_enabled(&c, "a11y_checker_ai_table_caption_generation").await? {
        return super::missing_template(&call, &x, c.course).await;
    }
    let bad = || call.enc.render(StatusCode::BAD_REQUEST, json!({ "error": "Table not found" }));
    let content_type = param_opt_str(call.params.value("content_type")).unwrap_or_default();
    let raw_id = param_opt_str(call.params.value("content_id")).unwrap_or_default();
    let path = param_opt_str(call.params.value("path")).unwrap_or_default();
    if content_type.trim().is_empty()
        || raw_id.trim().is_empty()
        || path.trim().is_empty()
        || !raw_id.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(bad());
    }
    let Ok(cid) = raw_id.parse::<i64>() else {
        return Ok(bad());
    };
    let Some(html) = load_generate_html(&c, &content_type, cid).await? else {
        return Ok(bad());
    };
    let preview = canvas_a11y::fix::preview_element(&html, "table-caption", &path).ok().flatten();
    let is_table = preview
        .as_ref()
        .is_some_and(|(frag, _)| frag.trim_start().to_ascii_lowercase().starts_with("<table"));
    if !is_table {
        return Ok(bad());
    }
    // OSS `CedarClient` only defines `.enabled?` (no `.conversation`).
    Err(Fallback::raised(
        "NoMethodError",
        "undefined method 'conversation' for class CedarClient".into(),
    ))
}

/// `POST /courses/{course_id}/accessibility/generate/alt_text`
pub(super) async fn generate_alt_text(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, generate_alt_text_action(call, x))).await
}

async fn generate_alt_text_action(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    if !ai_feature_enabled(&c, "a11y_checker_ai_alt_text_generation").await? {
        return super::missing_template(&call, &x, c.course).await;
    }
    let invalid = || call.enc.render(StatusCode::BAD_REQUEST, json!({ "error": "Invalid or missing parameters" }));
    let content_type = param_opt_str(call.params.value("content_type")).unwrap_or_default();
    let raw_id = param_opt_str(call.params.value("content_id")).unwrap_or_default();
    let path = param_opt_str(call.params.value("path")).unwrap_or_default();
    if content_type.trim().is_empty()
        || raw_id.trim().is_empty()
        || path.trim().is_empty()
        || !raw_id.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(invalid());
    }
    let Ok(cid) = raw_id.parse::<i64>() else {
        return Ok(invalid());
    };
    let Some(html) = load_generate_html(&c, &content_type, cid).await? else {
        return Ok(invalid());
    };
    let Some((frag, _)) = canvas_a11y::fix::preview_element(&html, "img-alt", &path).ok().flatten() else {
        return Ok(invalid());
    };
    let Some(src) = find_attr_in_fragment(&frag, "src") else {
        return Ok(invalid());
    };
    let Some(att_id) = extract_file_id_from_src(&src) else {
        return Ok(invalid());
    };
    let Some(att) = db::find_attachment_basic(c.env.pool, att_id).await? else {
        return Ok(call.enc.render(StatusCode::NOT_FOUND, json!({ "error": "Attachment not found" })));
    };
    let me = call.ctx.login.as_ref().expect("check verified login").user.id;
    let now = call.ctx.clock.now_naive();
    let fscope = FilesScope {
        users: vec![UserId(me)],
        attachments: vec![att.id],
        ..Default::default()
    };
    let facts = load_files(c.env.pool, &fscope).await?;
    let can_read = PolicyFlags::new(c.env.registry)
        .settle(&c.env, |flags| {
            let p = Policy::new(&facts, flags, now);
            facts
                .files
                .attachments
                .get(&att.id)
                .is_some_and(|a| p.grants(a, Some(UserId(me)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(call.enc.render(
            StatusCode::FORBIDDEN,
            json!({ "error": "You do not have permission to access this attachment" }),
        ));
    }
    if att.size.unwrap_or(i64::MAX) > AI_ALT_TEXT_MAX_IMAGE_SIZE {
        return Ok(call.enc.render(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": "Attachment exceeds the maximum allowed size" }),
        ));
    }
    if !att
        .content_type
        .as_deref()
        .is_some_and(|ct| SUPPORTED_IMAGE_TYPES.contains(&ct))
    {
        return Ok(call.enc.render(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({ "error": "Attachment type is not supported" }),
        ));
    }
    // OSS `CedarClient` only defines `.enabled?` (no `.generate_alt_text`).
    Err(Fallback::raised(
        "NoMethodError",
        "undefined method 'generate_alt_text' for class CedarClient".into(),
    ))
}

// ---------------------------------------------------------------------------
// 4. Legacy `Accessibility::IssuesController` (`POST`/`PATCH`/`PUT /accessibility/issues`)
// ---------------------------------------------------------------------------

async fn check_issues_tab(call: &Call, c: &Checked<'_>) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().expect("check verified login").user.id;
    grants_any(
        &c.env,
        me,
        c.course,
        &["manage_course_content_add", "manage_course_content_edit", "manage_course_content_delete"],
        call.ctx.clock.now_naive(),
    )
    .await
}

fn legacy_check_html(html: &str) -> Result<Map<String, Value>, Fallback> {
    let issues = canvas_a11y::check_content(html).map_err(super::check_raised)?;
    let count = issues.len();
    let severity = if count > 30 {
        "high"
    } else if count > 2 {
        "medium"
    } else if count > 0 {
        "low"
    } else {
        "none"
    };
    let list: Vec<Value> = issues
        .into_iter()
        .map(|i| {
            let rule = rules::RULES.iter().find(|r| r.id == i.rule_id);
            let why = match rule.and_then(|r| r.why.as_ref()) {
                None => Value::Null,
                Some(rules::Text::One(s)) => json!(s),
                Some(rules::Text::Many(v)) => json!(v),
            };
            json!({
                "id": canvas_db::submissions_grading::generate_uuid_v4(),
                "rule_id": i.rule_id,
                "element": i.element,
                "display_name": rule.and_then(|r| r.display_name),
                "message": rule.and_then(|r| r.message),
                "why": why,
                "path": i.path,
                "severity": "error",
                "issue_url": rule.and_then(|r| r.link),
                "form": i.form,
            })
        })
        .collect();
    let mut m = Map::new();
    m.insert("count".into(), json!(count));
    m.insert("severity".into(), json!(severity));
    m.insert("issues".into(), Value::Array(list));
    Ok(m)
}

fn filter_legacy_map(map: Map<String, Value>, query: &str) -> Value {
    let q = query.to_lowercase();
    let filtered: Vec<Value> = map
        .into_values()
        .filter(|v| {
            v.as_object().is_some_and(|obj| {
                obj.values().any(|val| {
                    let s = match val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    s.to_lowercase().contains(&q)
                })
            })
        })
        .collect();
    Value::Array(filtered)
}

/// `POST /courses/{course_id}/accessibility/issues`
pub(super) async fn issues_create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, issues_create_action(call, x))).await
}

async fn issues_create_action(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    if !check_issues_tab(&call, &c).await? {
        return super::missing_template(&call, &x, c.course).await;
    }
    let pool = c.env.pool;
    let search = param_opt_str(call.params.value("search")).filter(|s| !s.trim().is_empty());
    let pages_rows = db::list_course_wiki_pages_for_issues(pool, c.course).await?;
    let assign_rows = db::list_course_assignments_for_issues(pool, c.course).await?;
    let ann_rows = db::list_course_announcements_for_issues(pool, c.course).await?;
    let topic_rows = db::list_course_discussion_topics_for_issues(pool, c.course).await?;
    let syllabus = db::load_course_syllabus_info(pool, c.course).await?;

    let total = pages_rows.len() + assign_rows.len() + ann_rows.len() + topic_rows.len();
    let skip_scan = total > MAX_ACCESSIBILITY_SCAN_RESOURCES;

    let build_collection = |rows: &[db::LegacyIssueResourceRow], seg: &str, use_slug: bool| -> Result<Value, Fallback> {
        if skip_scan {
            let arr: Vec<Value> = rows
                .iter()
                .map(|r| {
                    let key = if use_slug {
                        r.url_slug.clone().unwrap_or_else(|| r.id.to_string())
                    } else {
                        r.id.to_string()
                    };
                    json!({
                        "title": r.title,
                        "published": r.workflow_state == "active" || r.workflow_state == "published",
                        "updated_at": r.updated_at.map(iso8601).unwrap_or_default(),
                        "url": format!("/courses/{}/{seg}/{key}", c.course),
                        "edit_url": format!("/courses/{}/{seg}/{key}/edit", c.course),
                    })
                })
                .collect();
            return Ok(Value::Array(arr));
        }
        let mut map = Map::new();
        for r in rows {
            let mut obj = legacy_check_html(r.body.as_deref().unwrap_or(""))?;
            let key = if use_slug {
                r.url_slug.clone().unwrap_or_else(|| r.id.to_string())
            } else {
                r.id.to_string()
            };
            obj.insert("title".into(), json!(r.title));
            obj.insert("published".into(), json!(r.workflow_state == "active" || r.workflow_state == "published"));
            obj.insert("updated_at".into(), json!(r.updated_at.map(iso8601).unwrap_or_default()));
            obj.insert("url".into(), json!(format!("/courses/{}/{seg}/{key}", c.course)));
            obj.insert("edit_url".into(), json!(format!("/courses/{}/{seg}/{key}/edit", c.course)));
            map.insert(r.id.to_string(), Value::Object(obj));
        }
        if let Some(ref q) = search {
            Ok(filter_legacy_map(map, q))
        } else {
            Ok(Value::Object(map))
        }
    };

    let pages_val = build_collection(&pages_rows, "pages", true)?;
    let assign_val = build_collection(&assign_rows, "assignments", false)?;
    let ann_val = build_collection(&ann_rows, "discussion_topics", false)?;
    let topic_val = build_collection(&topic_rows, "discussion_topics", false)?;
    let syllabus_val = match syllabus {
        Some(s) if s.syllabus_body.as_deref().is_some_and(|b| !b.trim().is_empty()) => {
            let mut obj = if skip_scan {
                Map::new()
            } else {
                legacy_check_html(s.syllabus_body.as_deref().unwrap_or(""))?
            };
            obj.insert("title".into(), json!("Syllabus"));
            obj.insert("published".into(), json!(s.workflow_state == "available"));
            obj.insert("updated_at".into(), json!(s.updated_at.map(iso8601).unwrap_or_default()));
            obj.insert("url".into(), json!(format!("/courses/{}/syllabus", c.course)));
            obj.insert("edit_url".into(), json!(format!("/courses/{}/syllabus/edit", c.course)));
            if let Some(ref q) = search {
                let q = q.to_lowercase();
                let matched = obj.values().any(|v| {
                    let s = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    s.to_lowercase().contains(&q)
                });
                if matched { Value::Object(obj) } else { json!({}) }
            } else {
                Value::Object(obj)
            }
        }
        _ => Value::Null,
    };

    let now = call.ctx.clock.now_naive();
    let last_checked = now.format("%b %-d, %Y").to_string();
    Ok(call.json(json!({
        "pages": pages_val,
        "assignments": assign_val,
        "announcements": ann_val,
        "discussion_topics": topic_val,
        "attachments": {},
        "syllabus": syllabus_val,
        "last_checked": last_checked,
        "accessibility_scan_disabled": skip_scan,
    })))
}

/// `PATCH`/`PUT /courses/{course_id}/accessibility/issues`
pub(super) async fn issues_update(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let x = extra(course, &req);
    api::serve_json(app, req, move |call| busted(x.xhr, issues_update_action(call, x))).await
}

async fn issues_update_action(call: Call, x: Extra) -> Outcome {
    let c = match check(&call, &x).await? {
        Ok(c) => c,
        Err(response) => return Ok(response),
    };
    if !check_issues_tab(&call, &c).await? {
        return super::missing_template(&call, &x, c.course).await;
    }
    let rule = param_opt_str(call.params.value("rule")).unwrap_or_default();
    let content_type = param_opt_str(call.params.value("content_type")).unwrap_or_default();
    let content_id = call.params.value("content_id");
    let path = param_opt_str(call.params.value("path"));
    let value = param_opt_str(call.params.value("value"));
    let id = match content_type.as_str() {
        "Syllabus" => c.course,
        "Page" | "Assignment" | "DiscussionTopic" | "Announcement" => {
            let parsed = match content_id {
                Some(Param::Str(s)) => crate::api::find::find_id(s)?,
                Some(Param::Num(n)) => n.parse::<i64>().ok(),
                _ => None,
            };
            let Some(id) = parsed else {
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
                    page_no_cache: true,
                    ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
                }));
            };
            id
        }
        _ => {
            return Err(Fallback::raised(
                "ArgumentError",
                format!("Unsupported resource type: {content_type}"),
            ));
        }
    };
    let res = match content_type.as_str() {
        "Page" => db::load_wiki_page(c.env.pool, id, Some(c.course)).await?,
        "Assignment" => db::load_assignment(c.env.pool, id, Some(c.course)).await?,
        "DiscussionTopic" | "Announcement" => db::load_discussion_topic(c.env.pool, id, Some(c.course)).await?,
        "Syllabus" => db::load_syllabus(c.env.pool, c.course).await?,
        _ => None,
    };
    let Some(res) = res else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", c.course, None)
        }));
    };
    let path_str = path.as_deref().unwrap_or("");
    let outcome = canvas_a11y::fix::run_fix(
        res.html.as_deref().unwrap_or(""),
        &rule,
        path_str,
        value.as_deref(),
        false,
    )
    .map_err(super::fix_failure)?;
    if let Some(err) = outcome.error {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "error": err })));
    }
    let Some(fixed_html) = outcome.content else {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "error": "Failed to apply fix" })));
    };
    let now = call.ctx.clock.now_naive();
    let mut tx = c.env.pool.begin().await.map_err(crate::api::raised::db_err)?;
    match content_type.as_str() {
        "Page" => db::update_wiki_page_body(&mut tx, id, res.extra_id, c.course, &fixed_html, now).await?,
        "Assignment" => db::update_assignment_description(&mut tx, id, c.course, &fixed_html, now).await?,
        "DiscussionTopic" | "Announcement" => db::update_discussion_topic_message(&mut tx, id, c.course, &fixed_html, now).await?,
        "Syllabus" => {
            let versioning = c.env.feature_enabled(&c.account, "syllabus_versioning").await?;
            crate::routes::courses::save_fixed_syllabus(&mut tx, c.course, &fixed_html, &call, versioning).await?;
        }
        _ => {}
    }
    tx.commit().await?;
    Ok(call.json(json!({ "success": true })))
}
