//! Wave 16 fuc-tail ports for `courses`:
//! - `POST /api/v1/courses/:course_id/youtube_migration/scan` (`courses#start_youtube_migration_scan`)
//! - `PUT /api/v1/courses/:course_id/youtube_migration/scan/:scan_id`: merge results and finish waiting scans
//! - `POST /api/v1/courses/:course_id/youtube_migration/convert`: validate and schedule conversion
//! - `GET /courses/:course_id/start_offline_web_export`: the 404 page when
//!   web exports are off for the viewer
//! - `GET /courses/:course_id/locks` (`courses#locks`): assignments

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::Value as Y;
use canvas_jobs::queue::Strand;
use serde_json::json;

use super::{Outcome, accept_language};
use crate::AppState;
use crate::api::{self, Call, Fallback};

const SCAN_TAG: &str = "youtube_embed_scan";

pub async fn start_youtube_migration_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| start_scan_action(call, course_id, lang)).await
}

/// `YoutubeMigrationService.queue_scan_course_for_embeds`.
async fn start_scan_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    let course_id = match super::w16_b2::check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let render = |id: i64, state: &str| {
        call.json(json!({ "id": id, "workflow_state": state, "resources": [], "total_count": 0 }))
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let last = canvas_jobs::progress::last(&mut conn, SCAN_TAG, "Course", course_id).await?;
    drop(conn);
    // `progress.pending? || progress.running?`
    if let Some(p) = last.filter(|p| matches!(p.workflow_state.as_str(), "queued" | "running")) {
        return Ok(render(p.id, &p.workflow_state));
    }
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = canvas_db::shards::global_id(shard, course_id);
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let progress = canvas_jobs::progress::create(&mut tx, SCAN_TAG, "Course", course_id, None, now).await?;
    let mut opts = canvas_jobs::ruby::progress_job_options(canvas_jobs::ruby::shard_id_from_default(shard));
    opts.strand = Strand::N(format!("{SCAN_TAG}_{global}"), None);
    canvas_jobs::ruby::progress_process_job(
        &mut tx,
        &progress,
        canvas_jobs::ruby::Target::Class("YoutubeMigrationService".into()),
        "scan",
        vec![],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(render(progress.id, &progress.workflow_state))
}

pub async fn update_youtube_migration_scan(
    State(app): State<AppState>,
    Path((course_id, scan_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_scan_action(call, course_id, scan_id, lang)).await
}

/// YoutubeMigrationService#process_new_quizzes_scan_update and
/// #reset_scan_status. A missing scan resets one waiting scan in this course.
async fn update_scan_action(call: Call, raw_course: String, raw_scan: String, lang: Option<String>) -> Outcome {
    use canvas_jobs::progress;
    let course_id = match super::w16_b2::check_youtube_migration_api(&call, &raw_course, lang.as_deref()).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let status = match call.params.require("new_quizzes_scan_status") {
        Ok(value) => value,
        Err(e) => return Ok(call.error(e)),
    };
    let pool = call.ctx.app.db.default_pool();
    let scan_id = ruby_to_i(&raw_scan);
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let target = canvas_db::courses_rows::youtube_scan_for_update(&mut tx, course_id, scan_id).await?;
    let found = target == Some(scan_id);
    if let Some(id) = target {
        let scan = progress::find(&mut tx, id).await?.ok_or(Fallback::NOT_FOUND)?;
        let mut results = super::settings::decode_settings_yaml(scan.results.as_deref())?;
        let mut state = if found { symbolize(status) } else { Y::Str("failed".into()) };
        set_entry(&mut results, Y::Symbol("new_quizzes_scan_status".into()), state.clone());
        if state.as_str() == Some("completed") {
            let data = call.params.value("new_quizzes_scan_results").map(symbolize).unwrap_or(Y::Nil);
            if !merge_scan_resources(&mut results, &data) {
                state = Y::Str("failed".into());
                set_entry(&mut results, Y::Symbol("new_quizzes_scan_status".into()), state);
            }
        }
        set_entry(&mut results, Y::Symbol("completed_at".into()), canvas_db::assignment_versions::yaml_time(now));
        progress::set_results(&mut tx, id, &canvas_core::yaml::encode(&Y::Hash(results)), now).await?;
        if scan.workflow_state == "waiting_for_external_tool" {
            progress::fire(&mut tx, id, progress::Event::Complete, now).await.map_err(Fallback::after_write)?;
        }
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    if found {
        Ok(call.json(json!({ "success": true })))
    } else {
        Ok(call.enc.render(axum::http::StatusCode::NOT_FOUND, json!({ "error": "Youtube Scan not found" })))
    }
}

fn symbolize(value: &api::Param) -> Y {
    match value {
        api::Param::List(items) => Y::Array(items.iter().map(symbolize).collect()),
        api::Param::Hash(map) => Y::Hash(map.iter().map(|(k, v)| (Y::Symbol(k.clone()), symbolize(v))).collect()),
        _ => super::settings::scalar_param_to_yaml(value).unwrap_or(Y::Nil),
    }
}

fn set_entry(entries: &mut Vec<(Y, Y)>, key: Y, value: Y) {
    if let Some((_, old)) = entries.iter_mut().find(|(k, _)| *k == key) {
        *old = value;
    } else {
        entries.push((key, value));
    }
}

fn merge_scan_resources(results: &mut Vec<(Y, Y)>, data: &Y) -> bool {
    use super::settings::get_yaml_val;
    let mut resources = match get_yaml_val(results, "resources") {
        Some(Y::Hash(items)) => items.clone(),
        None | Some(Y::Nil) => vec![],
        _ => return false,
    };
    match data.get("resources") {
        Some(Y::Array(items)) => {
            for item in items {
                if item.as_hash().is_none() {
                    return false;
                }
                let part = |key: &str| item.get(key).and_then(|v| v.key_to_s().ok()).unwrap_or_default();
                let key = format!("{}|{}", part("type"), part("id"));
                set_entry(&mut resources, Y::Str(key), item.clone());
            }
        }
        None | Some(Y::Nil) => {}
        _ => return false,
    }
    let count = |v: Option<&Y>| v.and_then(|v| v.as_i64().or_else(|| v.as_str().map(ruby_to_i))).unwrap_or(0);
    let total = count(get_yaml_val(results, "total_count")) + count(data.get("total_count"));
    set_entry(results, Y::Symbol("resources".into()), Y::Hash(resources));
    set_entry(results, Y::Symbol("total_count".into()), Y::Int(total));
    true
}

pub async fn start_youtube_migration_convert(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        match super::w16_b2::check_youtube_migration_api(&call, &course_id, lang.as_deref()).await? {
            Ok(id) => convert_embed(call, id).await,
            Err(res) => Ok(res),
        }
    })
    .await
}

/// YoutubeMigrationService#convert_embed. Only the permitted scalar
/// attributes go into both the progress record and the worker arguments.
async fn convert_embed(call: Call, course_id: i64) -> Outcome {
    use canvas_jobs::{progress, ruby::{self, RubyValue}};
    use canvas_db::feature_flags::ContextRef;
    use api::Param;
    const UNSUPPORTED: &str = "YoutubeMigrationService::UnsupportedResourceTypeError";
    const MISSING: &str = "YoutubeMigrationService::EmbedNotFoundError";
    const RESOURCE: &str = "YoutubeMigrationService::ResourceNotFoundError";

    let fields = match call.params.require("embed") {
        Ok(Param::Hash(map)) => map,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };
    let mut embed = vec![];
    for key in ["width", "height", "field", "id", "content_id", "path", "resource_type", "src", "resource_group_key"] {
        if let Some(value) = fields.get(key).and_then(super::settings::scalar_param_to_yaml) {
            embed.push((Y::Str(key.into()), value));
        }
    }
    let id = fields.get("id").and_then(Param::text).map_or(0, ruby_to_i);
    set_entry(&mut embed, Y::Str("id".into()), Y::Int(id));
    let field = match fields.get("field") {
        Some(Param::Str(s)) => s,
        Some(other) => return Err(Fallback::no_method_on("to_sym", other)),
        None => return Err(Fallback::nil_method("to_sym")),
    };
    set_entry(&mut embed, Y::Str("field".into()), Y::Symbol(field.clone()));
    let embed = Y::HashWithIndifferentAccess(embed);
    let scan = match call.params.require("scan_id") {
        Ok(value) => value,
        Err(e) => return Ok(call.error(e)),
    };
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await?;
    let found = progress::find(&mut conn, ruby_to_i(&scan.ruby_to_s())).await?;
    drop(conn);
    let scan_row = found.filter(|r| r.tag == SCAN_TAG && r.context_type == "Course" && r.context_id == course_id)
        .ok_or_else(|| Fallback::raised(MISSING, format!(
            r#"Scan not found for id: {} caused by Couldn't find Progress with [WHERE "progresses"."tag" = $1 AND "progresses"."context_type" = $2 AND "progresses"."context_id" = $3 AND "progresses"."id" = $4]"#,
            scan.ruby_to_s()
        )))?;
    let kind = embed.get("resource_type").and_then(Y::as_str).unwrap_or("");
    let remote = matches!(kind, "QuizzesNext::Quiz" | "QuizzesNext::Quiz:Item" | "QuizzesNext::Quiz:Stimulus"
        | "QuizzesNext::Bank" | "QuizzesNext::Bank:Item" | "QuizzesNext::Bank:Stimulus");
    if !remote && !matches!(kind, "Assignment" | "WikiPage" | "Quizzes::Quiz" | "Quizzes::QuizQuestion"
        | "AssessmentQuestion" | "DiscussionTopic" | "Announcement" | "DiscussionEntry" | "CalendarEvent" | "Course" | "CourseSyllabus")
    {
        return Err(Fallback::raised(UNSUPPORTED, format!("Unsupported resource type: {kind}")));
    }
    let message = format!("{kind}|{id}");
    let key = embed.get("resource_group_key").and_then(Y::as_str).unwrap_or(&message);
    let parts: Vec<_> = key.trim_end_matches('|').split('|').collect();
    if parts.len() != 2 || parts.iter().any(|s| s.trim().is_empty()) {
        return Err(Fallback::raised(UNSUPPORTED, format!("Invalid resource group key: {key}")));
    }
    if let Some(raw) = scan_row.results.as_deref()
        && let Some(resources) = api::raised::yaml(raw)?.get("resources")
        && resources.as_hash().is_some_and(|entries| !entries.is_empty())
    {
        let lookup = if remote {
            format!("{}|{id}", kind.trim_end_matches(":Item").trim_end_matches(":Stimulus"))
        } else {
            key.to_owned()
        };
        let resource = resources.get(&lookup).ok_or_else(|| {
            Fallback::raised(MISSING, format!("Resource not found in scan for key: {lookup}"))
        })?;
        let Some(Y::Array(items)) = resource.get("embeds") else { return Err(Fallback::nil_method("any?")) };
        if !items.iter().any(|item| {
            item.get("src") == embed.get("src") && item.get("resource_type") == embed.get("resource_type")
                && item.get("field").and_then(|v| v.key_to_s().ok()).as_deref() == Some(field.as_str())
        }) {
            return Err(Fallback::raised(MISSING, format!("Embed not found in scan for resource: {lookup}")));
        }
    }
    if matches!(kind, "CourseSyllabus" | "Course") {
        if course_id != id {
            return Err(Fallback::raised(RESOURCE, "Course not found".into()));
        }
    } else if !remote && !canvas_db::courses_rows::youtube_resource_exists(pool, course_id, kind, id).await? {
        let scope = match kind {
            "Assignment" => r#" [WHERE "assignments"."type" = $1 AND "assignments"."context_id" = $2 AND "assignments"."context_type" = $3]"#,
            "WikiPage" => r#" [WHERE "wiki_pages"."context_id" = $1 AND "wiki_pages"."context_type" = $2]"#,
            "Quizzes::Quiz" => r#" [WHERE "quizzes"."context_id" = $1 AND "quizzes"."context_type" = $2]"#,
            "CalendarEvent" => r#" [WHERE "calendar_events"."context_id" = $1 AND "calendar_events"."context_type" = $2 AND (calendar_events.workflow_state<>'cancelled')]"#,
            "Announcement" | "DiscussionTopic" => r#" [WHERE "discussion_topics"."context_id" = $1 AND "discussion_topics"."context_type" = $2 AND (discussion_topics.workflow_state<>'deleted')]"#,
            _ => "",
        };
        let model = if kind == "Announcement" { "DiscussionTopic" } else { kind };
        return Err(Fallback::raised(RESOURCE, format!(
            "Resource not found for type: {kind}, id: {id} caused by Couldn't find {model} with 'id'={id}{scope}"
        )));
    }
    let uuid = canvas_db::users_rows::user_uuid(pool, call.ctx.user_id().ok_or(Fallback::UNAUTHORIZED)?).await?;
    let site = crate::site_admin::id(&call.ctx).await?;
    let high = super::settings::flag_enabled(&call, ContextRef::Account(site), "youtube_migration_high_priority").await?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = canvas_db::shards::global_id(shard, course_id);
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.strand = Strand::N(format!("youtube_embed_convert_{global}_{key}"), None);
    opts.priority = if high { canvas_jobs::queue::priority::HIGH } else { canvas_jobs::queue::priority::LOW };
    let results = canvas_core::yaml::encode(&Y::Hash(vec![(Y::Symbol("original_embed".into()), embed.clone())]));
    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    let job = progress::create(&mut tx, "youtube_embed_convert", "Course", course_id, None, now).await?;
    progress::set_message(&mut tx, job.id, &message, now).await.map_err(Fallback::after_write)?;
    progress::set_results(&mut tx, job.id, &results, now).await.map_err(Fallback::after_write)?;
    ruby::progress_process_job(
        &mut tx, &job, ruby::Target::Class("YoutubeMigrationService".into()), "perform_conversion",
        vec![RubyValue::Int(course_id), symbolize(scan).into(), embed.into()],
        vec![("user_uuid".into(), uuid.map_or(RubyValue::Nil, RubyValue::Str))], opts, false, now,
    ).await.map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;
    Ok(call.json(json!({ "id": job.id })))
}

/// Ruby `String#to_i`: leading sign and digits, else 0.
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let v = digits.parse::<i64>().unwrap_or(0);
    if neg { -v } else { v }
}

pub async fn locks(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve(app.clone(), Request::from_parts(parts, body), move |call| async move {
        let mut res = locks_action(call, course_id, wants_json, lang).await?;
        // `cache_buster`
        if !xhr && res.status().is_success() {
            let h = res.headers_mut();
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    })
    .await;
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

/// `courses#locks`: `locked_for?` per requested asset (no `check_policies`,
/// so teachers see locks too). Quizzes and topics stay in Rails.
async fn locks_action(call: Call, raw_course: String, wants_json: bool, lang: Option<String>) -> Outcome {
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, CourseId, UserId};

    super::english(&call, lang.as_deref()).await?;
    let course = match super::find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let me = call.ctx.user_id();
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = super::Perm::load(&call, &scope).await?;
    let read = perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read")).await?;
    if !read {
        if !wants_json {
            return Ok(crate::routes::files::unauthorized_page_marker_tab(Some(("Course", course.id)), None, true));
        }
        return crate::routes::files::web_refuse_no_store(&call, wants_json, Default::default());
    }
    let assets = match call.params.value("assets") {
        None | Some(api::Param::Null) => return Err(Fallback::nil_method("split")),
        Some(_) => call.params.get("assets").ok_or_else(|| {
            Fallback::raised("NoMethodError", "undefined method 'split'".into())
        })?,
    };

    // `asset.split("_")`, the last part the id, the rest the type
    let mut types: indexmap::IndexMap<String, Vec<String>> = indexmap::IndexMap::new();
    for asset in assets.split(',').filter(|a| !a.is_empty()) {
        let mut parts: Vec<&str> = asset.split('_').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let id = parts.pop().unwrap_or_default();
        types.entry(parts.join("_")).or_default().push(id.to_string());
    }
    let mut out = serde_json::Map::new();
    let mut touches = Vec::new();
    let mut missing = Vec::new();
    for (kind, ids) in types {
        if !matches!(kind.as_str(), "assignment" | "quiz" | "discussion_topic") {
            continue;
        }
        // `where(id: ids)`: an id `where` can't cast matches no row
        let ids: Vec<i64> = ids.iter().filter_map(|i| crate::api::find::where_id(i)).collect();
        let pool = call.ctx.app.db.default_pool();
        match kind.as_str() {
            "assignment" => {
                let rows = canvas_db::courses_rows::course_active_assignments_by_created(pool, course.id, &ids).await?;
                let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
                for (id, info) in super::locks::assignment_locks(&call, course.id, me, &ids, &mut touches).await? {
                    out.insert(format!("assignment_{id}"), super::locks::lock_value(info));
                }
            }
            "quiz" => {
                for (key, value) in super::locks::quiz_locks(&call, course.id, me, &ids, &mut perm, &mut missing, &mut touches).await? {
                    out.insert(key, value);
                }
            }
            _ => {
                for (id, info) in super::locks::topic_locks(&call, course.id, me, &ids).await? {
                    out.insert(format!("discussion_topic_{id}"), super::locks::lock_value(info));
                }
            }
        }
    }
    // available_for? creates missing progressions. Defer these writes until
    // all the requested asset types have been evaluated.
    if let Some(uid) = me.filter(|_| !missing.is_empty()) {
        let pool = call.ctx.app.db.default_pool();
        let row = canvas_db::modules_rows::find_course(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
        let mods = canvas_db::modules_rows::course_modules(pool, course.id, true).await?;
        let mut mp = crate::routes::modules::ModPerm::load(&call, scope, None, &[], &[]).await?;
        for m in missing.iter().filter_map(|id| mods.iter().find(|m| m.id == *id)) {
            crate::routes::modules::progression::find_or_create_progression(pool, &mut mp, &row, m, uid)
                .await.map_err(Fallback::after_write)?;
        }
    }
    crate::routes::modules::redirect_lock::enqueue_touch_on_unlock(&call, &touches).await.map_err(Fallback::after_write)?;
    Ok(call.json(serde_json::Value::Object(out)))
}

/// `render status: :not_found, template: "shared/errors/404_message"` in
/// the course layout, from inside an action that set no `js_env`.
pub(super) async fn render_404_message(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    ctx: crate::page::CourseShell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let p = ctx.page(crate::page::Page { js_env_from_view: true, ..crate::page::Page::default() });
    crate::page::error_pages::render_404_message(req, shell, headers, p).await
}

pub async fn start_offline_web_export(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    if req.method() == axum::http::Method::GET || req.method() == axum::http::Method::HEAD {
        let headers = req.headers().clone();
        return crate::page::serve(app, req, move |req| start_offline_web_export_page(req, course_id, headers)).await;
    }
    let (parts, body) = req.into_parts();
    let parts_clone = parts.clone();
    let req = Request::from_parts(parts, body);
    api::serve_json(app, req, move |call| async move {
        let headers = parts_clone.headers.clone();
        let mut page_req = crate::page::Req::from_parts(call.ctx, &parts_clone);
        page_req.params = call.params;
        start_offline_web_export_page(page_req, course_id, headers).await
    })
    .await
}

/// WebZipExport#export evaluates the initial progress for all modules
/// before MustViewModuleProgressor marks anything read. In sequential
/// modules an unmet, non-view requirement stops the walk.
async fn progress_offline_modules(
    req: &crate::page::Req,
    course_id: i64,
    user: i64,
    student: bool,
) -> Result<(), Fallback> {
    use crate::routes::modules::{ModPerm, progression, redirect_lock};
    use canvas_db::modules_rows as mdb;
    use canvas_policy::{enrollment_facts::GroupScope, ids::{CourseId, UserId}};

    let pool = req.ctx.app.db.default_pool();
    let mods = mdb::course_modules(pool, course_id, false).await?;
    if mods.is_empty() {
        return Ok(());
    }
    let course = mdb::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let ids: Vec<_> = mods.iter().map(|m| m.id).collect();
    let scope = GroupScope {
        courses: vec![CourseId(course_id)],
        users: vec![UserId(user)],
        ..Default::default()
    };
    let mut perm = ModPerm::load_ctx(&req.ctx, scope, None, &ids, &[]).await?;
    let now = req.ctx.clock.now_naive();
    let initial = progression::evaluate_for_modules(pool, &mut perm, &course, &mods, user, now).await?;
    if !student {
        return Ok(());
    }
    let mut tags = mdb::context_module_tags_for_modules(pool, &ids, false).await?;
    progression::filter_tags_for_da(pool, course_id, &[user], &mut tags, true).await?;
    let mut touches = vec![];
    for cm in &mods {
        let Some(prog) = initial.get(&cm.id) else { continue };
        let done = mdb::parse_requirements_met(prog.requirements_met.as_deref()).map_err(api::raised::stored_yaml)?;
        let reqs = mdb::parse_completion_requirements(cm.completion_requirements.as_deref()).map_err(api::raised::stored_yaml)?;
        for tag in tags.iter().filter(|tag| tag.context_module_id == Some(cm.id)) {
            if done.iter().any(|r| r.id == tag.id) {
                continue;
            }
            let locked = if let Some(id) = tag.content_id {
                let lock = redirect_lock::content_locked_for(&mut perm, &course, tag.content_type_str(), id, user).await?;
                touches.extend(lock.touch_on_unlock);
                lock.locked
            } else {
                false
            };
            if locked || !reqs.iter().any(|r| r.id == tag.id && r.kind == "must_view") {
                if cm.require_sequential_progress == Some(true) {
                    break;
                }
                continue;
            }
            let item = progression::ItemTag { tag_id: tag.id, context_module_id: cm.id, position: tag.position };
            progression::read_action(&req.ctx, course_id, user, &[item]).await?;
        }
    }
    if !touches.is_empty() {
        let call = Call {
            ctx: req.ctx.clone(),
            params: api::Params::from_query(""),
            enc: api::Encoding::default(),
            origin: req.base_url(),
        };
        redirect_lock::enqueue_touch_on_unlock(&call, &touches).await?;
    }
    Ok(())
}

/// `courses#start_offline_web_export`: 404 unless `allow_web_export_download?`,
/// else creates a `WebZipExport` + `Progress` (unless one is already running)
/// and enqueues `WebZipExport#export`, redirecting to `offline_web_exports`.
async fn start_offline_web_export_page(
    req: crate::page::Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if req.ctx.login.is_none() {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::halted_before_cache_buster);
    }
    let shell = crate::page::Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = crate::page::CourseShell::load(&req, &shell, cid, &["participate_as_student", "read_as_admin"]).await?;
    let pool = req.ctx.app.db.default_pool();
    let acct_enabled = super::w16_b2::account_offline_web_export_enabled(pool, ctx.course.account_id).await?;
    let course_full = canvas_db::courses_rows::course_by_id(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let cset = canvas_policy::facts::Settings::parse(course_full.settings.as_deref());
    let course_enabled = if cset.get("enable_offline_web_export").is_some() {
        cset.truthy("enable_offline_web_export")
    } else {
        acct_enabled
    };
    let allow_user = ctx.can("participate_as_student") || ctx.can("read_as_admin");
    if !(acct_enabled && course_enabled && allow_user) {
        return render_404_message(&req, &shell, ctx, &headers).await;
    }

    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let cutoff = now - chrono::Duration::hours(2);
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);

    let existing = canvas_db::courses_rows::running_web_zip_export(pool, cid, me).await?;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let mut already_running = false;
    if let Some(existing) = existing {
        let stuck = existing.progress_updated_at.is_some_and(|u| u < cutoff);
        if stuck {
            canvas_db::courses_rows::fail_stuck_web_zip_export(&mut *tx, existing.id, existing.progress_id, now)
                .await
                .map_err(Fallback::after_write)?;
        } else {
            already_running = true;
        }
    }
    if !already_running {
        progress_offline_modules(&req, cid, me, ctx.can("participate_as_student"))
            .await.map_err(Fallback::after_write)?;
        let (export_id, _progress_id) =
            canvas_db::courses_rows::create_web_zip_export(&mut *tx, cid, me, now)
                .await
                .map_err(Fallback::after_write)?;
        let pm = canvas_jobs::ruby::PerformableMethod::on_record("WebZipExport", export_id, "export")
            .kwarg("synchronous", canvas_jobs::ruby::RubyValue::Bool(true))
            .permanent_fail_cb("mark_as_failed")
            .sender(canvas_jobs::ruby::Sender::SelfObject);
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(pm);
        let opts = canvas_jobs::ruby::RubyOptions {
            priority: canvas_jobs::queue::priority::LOW,
            shard_id,
            ..Default::default()
        };
        canvas_jobs::ruby::enqueue(&mut *tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await.map_err(Fallback::after_write)?;

    let loc = format!("{}/courses/{cid}/offline_web_exports", req.base_url());
    crate::routes::modules::redirect_302(&loc, true).map_err(|_| Fallback::AFTER_WRITE)
}
