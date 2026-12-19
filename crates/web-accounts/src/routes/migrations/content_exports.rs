//! `ContentExportsApiController` and `ContentExportsController` JSON routes:
//! - `GET/POST /api/v1/{courses,groups,users}/:id/content_exports` (`index`, `create`)
//! - `GET /api/v1/{courses,groups,users}/:id/content_exports/:id` (`show`)
//! - `PUT /api/v1/courses/:course_id/content_exports/:id` (`update`)
//! - `PUT /api/v1/{courses,groups,users}/:id/content_exports/:id/fail` (`fail`)
//! - `GET /api/v1/courses/:course_id/content_list` (`content_list`)
//! - `GET /courses/:course_id/content_exports/:id` (`ContentExportsController#show`)
//! - `POST /courses/:course_id/content_exports` (`ContentExportsController#create`)
//! - `DELETE /courses/:course_id/content_exports/:id` (`ContentExportsController#destroy`)

use std::collections::BTreeSet;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_core::yaml::RubyValue;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as db, ContentExportRow};
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default,
};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::content_migrations::{
    can_read_content_export, format_course_selective_content, is_valid_selective_type,
};
use super::{
    MigContext, Outcome, Perm, bad_request_msg, encode_hwia, hash_get, hash_set_str, iso8601,
    load_context, not_found, page_bounds, param_as_str, param_to_boolean, find_param, where_param, parse_yaml_doc,
    process_copy_params, require_user, resolve_course, unauthorized, uniq_i64, with_links,
    yaml_hash_entries,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Courses API
        .route(
            "/api/v1/courses/{course_id}/content_exports",
            ported(get(course_index).post(course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_exports.json",
            ported(get(course_index).post(course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_exports/{id}",
            ported(get(course_show).put(course_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_exports/{id}/fail",
            ported(put(course_fail)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_list",
            ported(get(course_content_list)),
        )
        // Groups API
        .route(
            "/api/v1/groups/{group_id}/content_exports",
            ported(get(group_index).post(group_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_exports/{id}",
            ported(get(group_show)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_exports/{id}/fail",
            ported(put(group_fail)),
        )
        // Users API
        .route(
            "/api/v1/users/{user_id}/content_exports",
            ported(get(user_index).post(user_create)),
        )
        .route(
            "/api/v1/users/{user_id}/content_exports/{id}",
            ported(get(user_show)),
        )
        .route(
            "/api/v1/users/{user_id}/content_exports/{id}/fail",
            ported(put(user_fail)),
        )
        // Web JSON endpoints on ContentExportsController (`POST /courses/:course_id/content_exports`, `GET/DELETE .../content_exports/:id`)
        .route(
            "/courses/{course_id}/content_exports",
            ported(post(web_course_create).get(super::exports_page::index_html)),
        )
        .route(
            "/courses/{course_id}/content_exports/{id}",
            ported(get(web_course_show).delete(web_course_destroy)),
        )
        // The same actions through `resource :dashboard`: the context is the current user
        .route(
            "/dashboard/data_exports",
            ported(post(web_user_create).get(super::user_exports_page::user_index_html)),
        )
        .route("/dashboard/data_exports/{id}", ported(get(web_user_show).delete(web_user_destroy)))
}

async fn course_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Course", id)).await
}
async fn group_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Group", id)).await
}
async fn user_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "User", id)).await
}

async fn course_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Course", cid, id)).await
}
async fn group_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Group", cid, id)).await
}
async fn user_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "User", cid, id)).await
}

async fn course_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "Course", id)).await
}
async fn group_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "Group", id)).await
}
async fn user_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "User", id)).await
}

async fn course_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, cid, id)).await
}

async fn course_fail(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| fail_action(call, "Course", cid, id)).await
}
async fn group_fail(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| fail_action(call, "Group", cid, id)).await
}
async fn user_fail(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| fail_action(call, "User", cid, id)).await
}

async fn course_content_list(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| content_list_action(call, id)).await
}

async fn web_course_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| web_create_action(call, id)).await
}
async fn web_course_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| web_show_action(call, cid, id)).await
}
async fn web_course_destroy(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| web_destroy_action(call, cid, id)).await
}
async fn web_user_create(State(app): State<AppState>, req: Request) -> Response {
    crate::routes::grading_content::serve_web(app, req, true, web_user_create_action).await
}
async fn web_user_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    crate::routes::grading_content::serve_web(app, req, false, move |call| web_user_find_action(call, id, false)).await
}
async fn web_user_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    crate::routes::grading_content::serve_web(app, req, true, move |call| web_user_find_action(call, id, true)).await
}

// ---------------------------------------------------------------------------
// ContentExport serializer
// ---------------------------------------------------------------------------

pub(super) async fn serialize_content_exports(
    call: &Call,
    exports: &[ContentExportRow],
    includes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let migrated_quiz = includes.contains(&"migrated_quiz");
    let migrated_assignment = !migrated_quiz && includes.contains(&"migrated_assignment");

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let expire_days: i64 = db::setting_value(pool, "content_exports_expire_after_days")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);

    let eids: Vec<i64> = exports.iter().map(|e| e.id).collect();
    let progresses = db::find_progress_by_contexts(pool, "ContentExport", &eids).await?;

    let mut att_ids = Vec::new();
    let mut expired_flags = Vec::with_capacity(exports.len());
    for e in exports {
        let mut is_expired = expire_days > 0 && e.created_at < now - TimeDelta::days(expire_days);
        if is_expired {
            if let Some(uid) = e.user_id {
                if db::user_has_content_share(pool, uid, e.id).await? {
                    is_expired = false;
                }
            }
        }
        expired_flags.push(is_expired);
        let for_copy = matches!(
            e.export_type.as_deref(),
            Some("course_copy") | Some("master_course_copy") | Some("course_template_copy")
        );
        if let Some(aid) = e.attachment_id {
            if !for_copy && !is_expired {
                att_ids.push(aid);
            }
        }
    }

    let att_ids = uniq_i64(att_ids);
    let att_ctx = if !att_ids.is_empty() {
        let need = AttachmentNeed {
            attachments: att_ids.clone(),
            now: Some(now),
            ..AttachmentNeed::default()
        };
        let arows = AttachmentRows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        let fscope = arows.policy_scope(me, call.ctx.domain_root_account.id);
        let facts = load_files(pool, &fscope).await?;
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        Some((arows, facts, site_admin))
    } else {
        None
    };

    let include_nq_settings = includes.contains(&"new_quizzes_export_settings");
    let mut out = Vec::with_capacity(exports.len());

    for (idx, e) in exports.iter().enumerate() {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(e.id));
        obj.insert("user_id".into(), json!(e.user_id));
        obj.insert("created_at".into(), json!(iso8601(e.created_at)));
        obj.insert("workflow_state".into(), json!(e.workflow_state));
        obj.insert("export_type".into(), json!(e.export_type));
        if e.context_type.as_deref() == Some("Course") {
            obj.insert("course_id".into(), json!(e.context_id));
        }

        let for_copy = matches!(
            e.export_type.as_deref(),
            Some("course_copy") | Some("master_course_copy") | Some("course_template_copy")
        );
        if let (Some(aid), Some((arows, facts, site_admin))) = (e.attachment_id, att_ctx.as_ref()) {
            if !for_copy && !expired_flags[idx] && arows.attachments.contains_key(&aid) {
                let env = canvas_flags::Env {
                    pool,
                    registry: &call.ctx.app.flags,
                    site_admin_id: *site_admin,
                    domain_root_account_id: Some(call.ctx.domain_root_account.id),
                    local: call.ctx.app.test_mode,
                };
                let mut pf = PolicyFlags::new(&call.ctx.app.flags);
                let url_opts = AttachmentUrlOpts::default();
                let opts = AttachmentOpts {
                    can_view_hidden_files: Some(true),
                    ..AttachmentOpts::default()
                };
                let att_val = pf
                    .settle(&env, |features| {
                        let p = Policy::new(facts, features, now);
                        attachment_json(
                            &p,
                            arows,
                            me,
                            call.ctx.domain_root_account.id,
                            &call.origin,
                            aid,
                            &url_opts,
                            &opts,
                        )
                    })
                    .await?;
                let att_val = super::export_attachment_json(att_val);
                obj.insert("attachment".into(), Value::Object(att_val));
            }
        }

        if let Some(p) = progresses.get(&e.id) {
            obj.insert(
                "progress_url".into(),
                json!(format!("{}/api/v1/progress/{}", call.origin, canvas_core::id::GlobalId(p.id).to_param())),
            );
        }

        if migrated_quiz || migrated_assignment {
            export_quizzes_next(call, e, migrated_quiz, &mut obj).await?;
        }

        if include_nq_settings {
            let parsed = parse_yaml_doc(e.settings.as_deref());
            let nq_url = parsed
                .as_ref()
                .and_then(|v| v.get("new_quizzes_export_url"))
                .and_then(|v| v.as_str());
            let nq_state = parsed
                .as_ref()
                .and_then(|v| v.get("new_quizzes_export_state"))
                .and_then(|v| v.as_str());
            obj.insert("new_quizzes_export_url".into(), json!(nq_url));
            obj.insert("new_quizzes_export_state".into(), json!(nq_state));
        }

        out.push(Value::Object(obj));
    }
    Ok(out)
}

async fn enqueue_content_export_job(
    pool: &canvas_db::PgPool,
    export_id: i64,
    opts_entries: Option<Vec<(RubyValue, RubyValue)>>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    enqueue_content_export_job_from(pool, export_id, opts_entries, canvas_jobs::ruby::Sender::default(), now).await
}

/// [`enqueue_content_export_job`] with the `sender` flags the caller records
/// (after `quizzes2_build_assignment` they read as a self-call).
async fn enqueue_content_export_job_from(
    pool: &canvas_db::PgPool,
    export_id: i64,
    opts_entries: Option<Vec<(RubyValue, RubyValue)>>,
    sender: canvas_jobs::ruby::Sender,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let pm = PerformableMethod::on_record("ContentExport", export_id, "export")
        .sender(sender)
        .arg(RubyValue::HashWithIndifferentAccess(
            opts_entries.unwrap_or_default(),
        ))
        .kwarg("synchronous", RubyValue::Bool(true))
        .permanent_fail_cb("fail_with_error!");
    let job = RubyJob::PerformableMethod(pm);
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        shard_id,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// API Actions: index, show, create, update, fail, content_list
// ---------------------------------------------------------------------------

async fn index_action(call: Call, kind: &str, ctx_raw: String) -> Outcome {
    // Note: `skip_before_action :require_user, only: [:create, :index, :show]`
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, is_admin) = perm
        .ask(|p| (ctx.grants(p, me, "read"), ctx.grants(p, me, "read_as_admin")))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (rows, total) = db::list_content_exports_api(
        pool,
        ctx.context_type(),
        ctx.id(),
        me_id,
        is_admin,
        limit,
        offset,
    )
    .await?;

    let items = serialize_content_exports(&call, &rows, &[]).await?;
    let url = format!("{}/api/v1/{}/{}/content_exports", call.origin, ctx.api_prefix(), canvas_core::id::GlobalId(ctx.id()).to_param());
    Ok(with_links(&call, call.json(Value::Array(items)), &url, total))
}

async fn show_action(call: Call, kind: &str, ctx_raw: String, id_raw: String) -> Outcome {
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(export) =
        db::find_content_export_in_context(pool, ctx.context_type(), ctx.id(), id, true, false)
            .await?
    else {
        return Ok(not_found(&call));
    };

    if !can_read_content_export(&call, &export).await? {
        return Ok(unauthorized(&call));
    }

    let mut list = serialize_content_exports(&call, &[export], &[]).await?;
    Ok(call.json(list.pop().unwrap()))
}

async fn create_action(call: Call, kind: &str, ctx_raw: String) -> Outcome {
    let export = match create_export(&call, kind, &ctx_raw).await? {
        Ok(e) => e,
        Err(res) => return Ok(res),
    };
    let includes = call.params.array("include");
    let inc_refs: Vec<&str> = includes.iter().map(String::as_str).collect();
    let export_id = export.id;
    let mut list = serialize_content_exports(&call, &[export], &inc_refs).await.map_err(Fallback::after_write)?;
    let mut json = list.pop().unwrap();
    // `initialize_job_progress` set `job_progress` in memory; for a remote
    // export it was saved on the login shard, where the association won't look.
    if let Value::Object(obj) = &mut json
        && !obj.contains_key("progress_url")
        && let Some(p) = db::created_progress(call.ctx.app.db.default_pool(), "ContentExport", export_id).await.map_err(Fallback::after_write)?
    {
        obj.insert(
            "progress_url".into(),
            json!(format!("{}/api/v1/progress/{}", call.origin, canvas_core::id::GlobalId(p).to_param())),
        );
    }
    Ok(call.json(json))
}

/// `create_content_export_from_api(params, context, current_user)`: the export
/// row, or the response Rails renders instead (404, 400, 401).
pub(super) async fn create_export(
    call: &Call,
    kind: &str,
    ctx_raw: &str,
) -> Result<Result<ContentExportRow, Response>, Fallback> {
    let call = call;
    let Some(ctx) = load_context(call, kind, ctx_raw).await? else {
        return Ok(Err(not_found(call)));
    };
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, is_admin) = perm
        .ask(|p| (ctx.grants(p, me, "read"), ctx.grants(p, me, "read_as_admin")))
        .await?;
    if !can_read {
        return Ok(Err(unauthorized(call)));
    }

    let export_type = call.params.get("export_type").unwrap_or("");
    let valid_type = match ctx {
        MigContext::Course(_) => matches!(export_type, "zip" | "qti" | "common_cartridge" | "quizzes2"),
        _ => export_type == "zip",
    };
    if !valid_type {
        return Ok(Err(bad_request_msg(call, "invalid export_type")));
    }

    // Check `quizzes2` params & newquizzes_on_quiz_page
    let mut quizzes2_build = None;
    if export_type == "quizzes2" {
        let Some(qid_raw) = call.params.get("quiz_id") else {
            return Ok(Err(bad_request_msg(call, "quiz_id required and must be a valid ID")));
        };
        if qid_raw.is_empty() || !qid_raw.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Err(bad_request_msg(call, "quiz_id required and must be a valid ID")));
        }
        let Ok(qid) = qid_raw.parse::<i64>() else {
            return Ok(Err(bad_request_msg(call, "Quiz could not be found")));
        };
        let pool = call.ctx.app.db.default_pool();
        if !db::course_has_quiz(pool, ctx.id(), qid).await? {
            return Ok(Err(bad_request_msg(call, "Quiz could not be found")));
        }
        if let MigContext::Course(ref c) = ctx {
            let qn = perm.feature_enabled(ContextRef::Course(c.id), "quizzes_next").await?;
            let nqp = perm
                .feature_enabled(ContextRef::Account(c.root_account_id), "newquizzes_on_quiz_page")
                .await?;
            if qn && nqp {
                let Some(src) = canvas_db::quizzes_store::quizzes2_source(pool, c.id, qid).await? else {
                    return Ok(Err(bad_request_msg(call, "Quiz could not be found")));
                };
                let prep = crate::routes::assignments::api_crud::prepare_quizzes2_assignment(&call, c.id, c.account_id).await?;
                // `Assignment.find_by(id: params[:failed_assignment_id])`
                let failed = match call.params.get("failed_assignment_id").and_then(crate::api::find::where_id) {
                    Some(id) => db::failed_quizzes2_assignment(pool, id).await?,
                    None => None,
                };
                quizzes2_build = Some((qid, src, prep, failed));
            }
        }
    }

    // Recheck `authorized_action(export, current_user, :create)`:
    // admins (`read_as_admin`) can create any type; non-admins can create `zip` / `user_data` if `read`.
    let can_create = is_admin || (matches!(export_type, "zip" | "user_data") && can_read);
    if !can_create {
        return Ok(Err(unauthorized(call)));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let is_cc_type = matches!(
        export_type,
        "common_cartridge" | "course_copy" | "master_course_copy" | "qti" | "quizzes2"
    );
    let global_identifiers = if is_cc_type {
        !db::has_local_identifier_cc_export(pool, ctx.context_type(), ctx.id()).await?
    } else {
        false
    };

    let mut settings_entries: Vec<(RubyValue, RubyValue)> = Vec::new();
    if param_to_boolean(call.params.value("skip_notifications")) {
        hash_set_str(&mut settings_entries, "skip_notifications", RubyValue::Bool(true));
    }
    if param_to_boolean(call.params.value("selective_content_tag_export")) {
        hash_set_str(
            &mut settings_entries,
            "selective_content_tag_export",
            RubyValue::Bool(true),
        );
    }

    let select_map = match call.params.value("select") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let selected_content_val = if export_type == "quizzes2" {
        RubyValue::Str(call.params.get("quiz_id").unwrap_or("").into())
    } else if let Some(smap) = select_map {
        RubyValue::HashWithIndifferentAccess(process_copy_params(
            smap,
            true,
            export_type == "zip",
            global_identifiers,
            canvas_db::shards::default_shard_id(pool).await?,
        ))
    } else {
        match export_type {
            "qti" => RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("all_quizzes".into()),
                RubyValue::Bool(true),
            )]),
            "zip" => RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("all_attachments".into()),
                RubyValue::Bool(true),
            )]),
            _ => RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("everything".into()),
                RubyValue::Bool(true),
            )]),
        }
    };
    hash_set_str(&mut settings_entries, "selected_content", selected_content_val);

    let mut workflow_state = "created";

    // `prepare_new_quizzes_export` for `common_cartridge` on Course
    if export_type == "common_cartridge" {
        if let MigContext::Course(ref c) = ctx {
            let nq_cc = perm
                .feature_enabled(ContextRef::Account(perm.site_admin), "new_quizzes_common_cartridge")
                .await?;
            if !nq_cc {
                hash_set_str(&mut settings_entries, "contains_new_quizzes", RubyValue::Bool(false));
            } else if let Some(smap) = select_map {
                let selected_aids = collect_selected_assignments(pool, c.id, smap).await?;
                let nq_ids =
                    db::course_new_quiz_assignment_ids(pool, c.id, Some(&selected_aids)).await?;
                let has_nq = !nq_ids.is_empty();
                if has_nq {
                    hash_set_str(
                        &mut settings_entries,
                        "selected_new_quizzes",
                        RubyValue::Array(nq_ids.into_iter().map(RubyValue::Int).collect()),
                    );
                }
                hash_set_str(
                    &mut settings_entries,
                    "contains_new_quizzes",
                    RubyValue::Bool(has_nq),
                );
                if has_nq {
                    workflow_state = "waiting_for_external_tool";
                }
            } else {
                let nq_ids = db::course_new_quiz_assignment_ids(pool, c.id, None).await?;
                let has_nq = !nq_ids.is_empty();
                hash_set_str(
                    &mut settings_entries,
                    "contains_new_quizzes",
                    RubyValue::Bool(has_nq),
                );
                if has_nq {
                    workflow_state = "waiting_for_external_tool";
                }
            }
        }
    }

    // `user_time_zone` setting (ActiveSupport::TimeZone::MAPPING[Time.zone.name])
    let tz_name = resolve_user_iana_tz(&call).await?;
    if let Some(tz) = tz_name {
        hash_set_str(&mut settings_entries, "user_time_zone", RubyValue::Str(tz));
    }

    let settings_yaml_entries = settings_entries.clone();
    let settings_yaml = encode_hwia(settings_entries);
    let export = db::insert_content_export(
        pool,
        ctx.context_type(),
        ctx.id(),
        me_id,
        export_type,
        workflow_state,
        Some(&settings_yaml),
        Some(0.0),
        global_identifiers,
        now,
    )
    .await?;

    db::create_progress_on_login(
        pool,
        "ContentExport",
        export.id,
        "content_export",
        me_id,
        "queued",
        now,
    )
    .await?;

    let built_quizzes2 = quizzes2_build.is_some();
    let export = match (quizzes2_build, &ctx) {
        (Some((qid, src, prep, failed)), MigContext::Course(c)) => {
            quizzes2_build_assignment(&call, export, settings_yaml_entries, c.id, c.root_account_id, qid, &src, &prep, failed)
                .await
                .map_err(crate::api::Fallback::after_write)?
        }
        _ => export,
    };

    if workflow_state != "waiting_for_external_tool" {
        let mut opts_entries = Vec::new();
        if let Some(v) = call.params.get("version") {
            opts_entries.push((RubyValue::Str("version".into()), RubyValue::Str(v.into())));
        }
        if let Some(fid) = call.params.get("failed_assignment_id") {
            opts_entries.push((
                RubyValue::Str("failed_assignment_id".into()),
                RubyValue::Str(fid.into()),
            ));
        }
        let sender = if call.ctx.app.test_mode || built_quizzes2 { canvas_jobs::ruby::Sender::SelfObject } else { canvas_jobs::ruby::Sender::default() };
        enqueue_content_export_job_from(pool, export.id, Some(opts_entries), sender, now).await?;
    }

    Ok(Ok(export))
}

/// `Api::V1::ContentExport#export_quizzes_next`: the migrated assignment of a
/// quizzes2 export, as a new quiz or as an assignment with its group's positions.
async fn export_quizzes_next(
    call: &Call,
    e: &ContentExportRow,
    as_quiz: bool,
    obj: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let (Some("Course"), Some(course_id)) = (e.context_type.as_deref(), e.context_id) else {
        return Ok(());
    };
    let parsed = parse_yaml_doc(e.settings.as_deref());
    let q2 = parsed.as_ref().and_then(|v| v.get("quizzes2")).filter(|v| !matches!(v, canvas_core::yaml::Value::Nil));
    // `quizzes_next?`
    if e.export_type.as_deref() != Some("quizzes2") && q2.is_none() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(root_account_id) = db::course_root_account_id(pool, course_id).await? else {
        return Ok(());
    };
    let perm = Perm::load(call, &GroupScope::default()).await?;
    if !perm.feature_enabled(ContextRef::Account(root_account_id), "newquizzes_on_quiz_page").await? {
        return Ok(());
    }
    let Some(global_id) = q2.and_then(|v| v.get("assignment")).and_then(|v| v.get("assignment_id")).and_then(|v| v.as_i64()) else {
        return Ok(());
    };
    let shard_base = canvas_db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD;
    let asg_id = if global_id > canvas_core::id::IDS_PER_SHARD { global_id - shard_base } else { global_id };
    let Some(row) = canvas_db::quizzes_store::new_quiz_assignment_full_by_id(pool, course_id, asg_id).await? else {
        return Ok(());
    };
    if as_quiz {
        let Some(v) = crate::routes::quizzes::new_quiz_json_by_id(call, course_id, asg_id).await? else {
            return Ok(());
        };
        obj.insert("migrated_quiz".into(), Value::Array(vec![v]));
    } else {
        let mut v = crate::routes::assignments::api_crud::assignment_api_json(call, course_id, asg_id).await?;
        let mut positions = Map::new();
        if let Some(gid) = row.assignment_group_id {
            for (id, pos) in canvas_db::assignments_store::active_assignment_positions_in_group(pool, gid).await? {
                positions.insert(id.to_string(), json!(pos));
            }
        }
        if let Value::Object(m) = &mut v {
            m.insert("new_positions".into(), Value::Object(positions));
        }
        obj.insert("migrated_assignment".into(), Value::Array(vec![v]));
    }
    Ok(())
}

/// `ContentExport#quizzes2_build_assignment` with `Quizzes2Exporter#export`:
/// mark exporting, restart the job progress, create the migrating assignment,
/// then point `selected_content` at the quiz and record the assignment payload.
async fn quizzes2_build_assignment(
    call: &Call,
    mut export: ContentExportRow,
    mut settings: Vec<(RubyValue, RubyValue)>,
    course_id: i64,
    root_account_id: i64,
    quiz_id: i64,
    src: &canvas_db::quizzes_store::Quizzes2Source,
    prep: &crate::routes::assignments::api_crud::Quizzes2Prep,
    failed: Option<(Option<i64>, Option<i32>)>,
) -> Result<ContentExportRow, Fallback> {
    use crate::routes::assignments::api_crud::{MigratedQuiz, Quizzes2Assignment, create_quizzes2_assignment};
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    db::update_content_export(pool, export.id, "exporting", export.settings.as_deref(), now).await?;
    let progress = db::reset_or_create_progress(pool, "ContentExport", export.id, "content_export", me_id, "running", now).await?;

    // `assignment_group(failed_assignment)`: the failed assignment's group, if any
    let (failed_group, position) = failed.unwrap_or((None, None));
    let group_id = match failed_group {
        Some(g) => g,
        None => {
            canvas_db::assignments_store::find_or_create_available_assignment_group(
                pool,
                course_id,
                Some(root_account_id),
                "Migrated Quizzes",
                "Migrated Quiz",
                now,
            )
            .await?
        }
    };
    let quiz_type = match src.quiz_type.as_deref() {
        Some("survey") => "ungraded_survey",
        Some("graded_survey") => "graded_survey",
        _ => "graded_quiz",
    };
    let settings_json = json!({
        "new_quizzes": { "type": quiz_type, "anonymous_participants": src.anonymous_submissions }
    })
    .to_string();
    let title = src.title.clone().unwrap_or_default();
    let migrated = create_quizzes2_assignment(
        call,
        prep,
        &Quizzes2Assignment {
            course_id,
            root_account_id,
            quiz_id,
            title: &title,
            points_possible: src.points_possible,
            due_at: src.due_at,
            unlock_at: src.unlock_at,
            lock_at: src.lock_at,
            assignment_group_id: group_id,
            position,
            workflow_state: "migrating",
            settings_json: &settings_json,
        },
    )
    .await?;

    let MigratedQuiz::Saved { id: asg_id, resource_link_id } = migrated else {
        // Quizzes2Exporter rescues the second save. ContentExport#add_error
        // only changes the in-memory export, while progress.fail! persists.
        use canvas_core::yaml::Value as Y;
        let s = |v: &str| Y::Str(v.into());
        let rc = call.ctx.request_context.as_ref();
        let message = "Validation failed: Score maximum can't be blank, Score maximum is not a number";
        let data = canvas_core::yaml::encode(&Y::Hash(vec![
            (s("inst.team"), s("quizzes")),
            (s("type"), s("course_export")),
            (s("request_id"), rc.map_or(Y::Nil, |r| Y::Str(r.id()))),
            (s("session_id"), rc.and_then(|r| r.log_session_id()).map_or(Y::Nil, Y::Str)),
            (s("meta_headers"), rc.map_or(Y::Nil, |r| Y::Str(r.meta()))),
            (s("exception_message"), s(message)),
            (s("hostname"), Y::Str(std::env::var("HOSTNAME").unwrap_or_default())),
            (s("pid"), Y::Int(std::process::id().into())),
        ]));
        canvas_db::auth_error_reports::insert_captured(
            pool, "course_export", message, &crate::api::error_report::unknown_email(), None, &data, now,
        ).await?;
        db::fail_progress(pool, progress.id, now).await?;
        export.workflow_state = "failed".into();
        return Ok(export);
    };
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let str_ = |s: &str| RubyValue::Str(s.into());
    let opt_str = |s: Option<&str>| s.map_or(RubyValue::Nil, |s| RubyValue::Str(s.into()));
    let key = super::cc_create_key(&format!("quizzes:quiz_{quiz_id}"), "", true);
    hash_set_str(
        &mut settings,
        "selected_content",
        RubyValue::HashWithIndifferentAccess(vec![(
            str_("quizzes"),
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str(key), RubyValue::Bool(true))]),
        )]),
    );
    let payload = vec![
        (str_("resource_link_id"), opt_str(resource_link_id.as_deref())),
        (str_("assignment_id"), RubyValue::Int(canvas_db::shards::global_id(default_shard, asg_id))),
        (str_("title"), opt_str(src.title.as_deref())),
        (str_("context_title"), opt_str(src.course_name.as_deref())),
        (str_("course_uuid"), opt_str(src.course_uuid.as_deref())),
        (str_("points_possible"), src.points_possible.map_or(RubyValue::Nil, RubyValue::Float)),
    ];
    hash_set_str(
        &mut settings,
        "quizzes2",
        RubyValue::HashWithIndifferentAccess(vec![(str_("assignment"), RubyValue::HashWithIndifferentAccess(payload))]),
    );
    let yaml = encode_hwia(settings);
    Ok(db::update_content_export(pool, export.id, "exporting", Some(&yaml), now).await?)
}

async fn collect_selected_assignments(
    pool: &canvas_db::PgPool,
    course_id: i64,
    smap: &indexmap::IndexMap<String, Param>,
) -> Result<Vec<i64>, canvas_db::Error> {
    let parse_ids = |p: Option<&Param>| -> Vec<i64> {
        let mut ids = Vec::new();
        if let Some(Param::List(items)) = p {
            for item in items {
                if let Some(s) = param_as_str(item) {
                    if let Ok(n) = s.parse::<i64>() {
                        ids.push(n);
                    }
                }
            }
        }
        ids
    };
    let mut all: BTreeSet<i64> = parse_ids(smap.get("assignments")).into_iter().collect();
    let mod_ids = parse_ids(smap.get("modules"));
    if !mod_ids.is_empty() {
        for id in db::course_assignment_ids_for_modules(pool, course_id, &mod_ids).await? {
            all.insert(id);
        }
    }
    let item_ids = parse_ids(smap.get("module_items"));
    if !item_ids.is_empty() {
        for id in db::course_assignment_ids_for_module_items(pool, course_id, &item_ids).await? {
            all.insert(id);
        }
    }
    Ok(all.into_iter().collect())
}

async fn resolve_user_iana_tz(call: &Call) -> Result<Option<String>, canvas_db::Error> {
    let raw = if let Some(ref login) = call.ctx.login {
        let pool = call.ctx.app.db.default_pool();
        let u = db::user_by_id(pool, login.user.id).await?;
        u.and_then(|u| u.time_zone)
    } else {
        None
    };
    let tz = raw.unwrap_or_else(|| "UTC".into());
    if tz.contains('/') {
        return Ok(Some(tz));
    }
    // Map common Rails ActiveSupport::TimeZone friendly names to IANA identifiers.
    let iana = match tz.as_str() {
        "UTC" => "Etc/UTC",
        "Mountain Time (US & Canada)" => "America/Denver",
        "Pacific Time (US & Canada)" => "America/Los_Angeles",
        "Central Time (US & Canada)" => "America/Chicago",
        "Eastern Time (US & Canada)" => "America/New_York",
        "Arizona" => "America/Phoenix",
        "Alaska" => "America/Juneau",
        "Hawaii" => "Pacific/Honolulu",
        "London" => "Europe/London",
        "Paris" => "Europe/Paris",
        "Berlin" => "Europe/Berlin",
        "Tokyo" => "Asia/Tokyo",
        "Sydney" => "Australia/Sydney",
        _ => "Etc/UTC",
    };
    Ok(Some(iana.into()))
}

async fn update_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    if course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope {
        users: vec![UserId(me_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let sa = perm.site_admin;
    let is_site_admin = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me, "read"))
        .await?;
    if !is_site_admin {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut export) =
        db::find_content_export_in_context(pool, "Course", course.id, id, false, true).await?
    else {
        return Ok(not_found(&call));
    };

    let Some(Param::Hash(ce_params)) = call.params.value("content_export") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "param is missing or the value is empty or invalid: content_export" }] }),
        )));
    };
    if ce_params.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "param is missing or the value is empty or invalid: content_export" }] }),
        )));
    }

    let nq_state = ce_params
        .get("new_quizzes_export_state")
        .and_then(param_as_str);
    let nq_url = ce_params.get("new_quizzes_export_url").and_then(param_as_str);

    let now = call.ctx.clock.now_naive();
    let mut settings = yaml_hash_entries(export.settings.as_deref());
    if let Some(ref st) = nq_state {
        if !st.is_empty() {
            hash_set_str(
                &mut settings,
                "new_quizzes_export_url",
                nq_url.clone().map(RubyValue::Str).unwrap_or(RubyValue::Nil),
            );
            hash_set_str(&mut settings, "new_quizzes_export_state", RubyValue::Str(st.clone()));
        }
    }

    let final_state = match hash_get(&settings, "new_quizzes_export_state") {
        Some(RubyValue::Str(s)) => s.clone(),
        _ => String::new(),
    };

    let mut wf = export.workflow_state.clone();
    if final_state == "failed" {
        // `export_fail_with_error(export, "New Quizzes failed to export")`
        let err_entry = RubyValue::Array(vec![
            RubyValue::Str("New Quizzes failed to export".into()),
            RubyValue::Int(me_id),
        ]);
        let mut errs = match hash_get(&settings, "errors") {
            Some(RubyValue::Array(a)) => a.clone(),
            _ => Vec::new(),
        };
        errs.push(err_entry);
        hash_set_str(&mut settings, "errors", RubyValue::Array(errs));
        wf = "failed".into();
        let progs = db::find_progress_by_contexts(pool, "ContentExport", &[export.id]).await?;
        if let Some(p) = progs.get(&export.id) {
            if matches!(p.workflow_state.as_str(), "queued" | "running") {
                db::fail_progress(pool, p.id, now).await?;
            }
        }
    }

    let settings_yaml = encode_hwia(settings);
    export = db::update_content_export(pool, export.id, &wf, Some(&settings_yaml), now).await?;

    if final_state == "completed" {
        enqueue_content_export_job(pool, export.id, None, now).await?;
    }

    let mut list =
        serialize_content_exports(&call, &[export], &["new_quizzes_export_settings"]).await.map_err(Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap()))
}

async fn fail_action(call: Call, kind: &str, ctx_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope {
        users: vec![UserId(me_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let sa = perm.site_admin;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me, "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut export) =
        db::find_content_export_in_context(pool, ctx.context_type(), ctx.id(), id, false, false)
            .await?
    else {
        return Ok(not_found(&call));
    };
    let now = call.ctx.clock.now_naive();
    let mut settings = yaml_hash_entries(export.settings.as_deref());
    let mut errs = match hash_get(&settings, "errors") {
        Some(RubyValue::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    errs.push(RubyValue::Array(vec![
        RubyValue::Str("manually marked failed by a site administrator".into()),
        RubyValue::Int(me_id),
    ]));
    hash_set_str(&mut settings, "errors", RubyValue::Array(errs));
    let settings_yaml = encode_hwia(settings);
    export = db::update_content_export(pool, export.id, "failed", Some(&settings_yaml), now).await?;
    let progs = db::find_progress_by_contexts(pool, "ContentExport", &[export.id]).await?;
    if let Some(p) = progs.get(&export.id) {
        if matches!(p.workflow_state.as_str(), "queued" | "running") {
            db::fail_progress(pool, p.id, now).await?;
        }
    }
    let mut list = serialize_content_exports(&call, &[export], &[]).await.map_err(Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap()))
}

async fn content_list_action(call: Call, course_id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    if course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "read_as_admin"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let item_type = call.params.get("type").filter(|s| !s.is_empty());
    if !is_valid_selective_type(item_type) {
        return Ok(bad_request_msg(&call, "unsupported migration type"));
    }

    let pool = call.ctx.app.db.default_pool();
    let global_ids = !db::has_local_identifier_cc_export(pool, "Course", course.id).await?;
    let base_url = format!("{}/api/v1/courses/{}/content_list", call.origin, course.id);
    let data = format_course_selective_content(
        &call,
        course.id,
        &base_url,
        false,
        global_ids,
        item_type,
        false,
    )
    .await?;
    Ok(call.json(data))
}

// ---------------------------------------------------------------------------
// ContentExportsController web JSON endpoints (`/courses/:course_id/content_exports*`)
// ---------------------------------------------------------------------------

async fn render_web_export(
    call: &Call,
    perm: &Perm<'_>,
    export: &ContentExportRow,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let parsed = parse_yaml_doc(export.settings.as_deref());
    let err_msg = parsed
        .as_ref()
        .and_then(|v| v.get("errors"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.last())
        .map(super::yaml_to_json)
        .unwrap_or(Value::Null);

    let mut inner = Map::new();
    inner.insert("id".into(), json!(export.id));
    inner.insert("progress".into(), json!(export.progress));
    inner.insert("workflow_state".into(), json!(export.workflow_state));
    inner.insert("error_message".into(), err_msg);

    let expire_days: i64 = db::setting_value(pool, "content_exports_expire_after_days")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    let expired = expire_days > 0 && export.created_at < now - TimeDelta::days(expire_days);

    if let Some(aid) = export.attachment_id {
        if !expired {
            if let Some(att) = canvas_db::files_store::attachment_by_id(pool, aid).await? {
                let disable_v = perm
                    .feature_enabled(
                        ContextRef::Account(perm.site_admin),
                        "disable_verified_content_export_links",
                    )
                    .await?;
                let url = if disable_v || att.uuid.is_none() {
                    format!("{}/files/{aid}/download?download_frd=1", call.origin)
                } else {
                    format!(
                        "{}/files/{aid}/download?download_frd=1&verifier={}",
                        call.origin,
                        att.uuid.unwrap()
                    )
                };
                inner.insert("download_url".into(), json!(url));
            }
        }
    }

    Ok(call.json(json!({ "content_export": Value::Object(inner) })))
}

fn require_web_user(call: &Call) -> Result<Option<Response>, Fallback> {
    if let Some(mut res) = require_user(call)? {
        res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
        return Ok(Some(res));
    }
    Ok(None)
}

async fn web_show_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_web_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope {
        users: vec![UserId(me_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "read") && p.grants(c, me, "read_as_admin"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(export) =
        db::find_visible_content_export_for_web(pool, "Course", course.id, me_id, true, id).await?
    else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": { "base": "Export does not exist" } }),
        )));
    };
    render_web_export(&call, &perm, &export).await
}

async fn web_create_action(call: Call, course_id_raw: String) -> Outcome {
    if let Some(res) = require_web_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope {
        users: vec![UserId(me_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "read") && p.grants(c, me, "read_as_admin"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if let Some(running) =
        db::find_running_content_export_for_web(pool, "Course", course.id, me_id, true).await?
    {
        return render_web_export(&call, &perm, &running).await;
    }

    let global_identifiers = !db::has_local_identifier_cc_export(pool, "Course", course.id).await?;
    let mut settings_entries: Vec<(RubyValue, RubyValue)> = Vec::new();
    let mut workflow_state = "created";

    let export_type = if call.params.get("export_type") == Some("qti") {
        let copy_val = match call.params.value("copy") {
            Some(Param::Hash(h)) => RubyValue::Hash(
                h.iter()
                    .map(|(k, v)| (RubyValue::Str(k.clone()), super::param_to_ruby_value(v)))
                    .collect(),
            ),
            _ => RubyValue::Hash(Vec::new()),
        };
        hash_set_str(&mut settings_entries, "selected_content", copy_val);
        "qti"
    } else {
        hash_set_str(
            &mut settings_entries,
            "selected_content",
            RubyValue::Hash(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]),
        );
        let nq_cc = perm
            .feature_enabled(ContextRef::Account(perm.site_admin), "new_quizzes_common_cartridge")
            .await?;
        if !nq_cc {
            hash_set_str(&mut settings_entries, "contains_new_quizzes", RubyValue::Bool(false));
        } else {
            let nq_ids = db::course_new_quiz_assignment_ids(pool, course.id, None).await?;
            let has_nq = !nq_ids.is_empty();
            hash_set_str(&mut settings_entries, "contains_new_quizzes", RubyValue::Bool(has_nq));
            if has_nq {
                workflow_state = "waiting_for_external_tool";
            }
        }
        "common_cartridge"
    };

    let settings_yaml = encode_hwia(settings_entries);
    let export = db::insert_content_export(
        pool,
        "Course",
        course.id,
        Some(me_id),
        export_type,
        workflow_state,
        Some(&settings_yaml),
        Some(0.0),
        global_identifiers,
        now,
    )
    .await?;

    if workflow_state != "waiting_for_external_tool" {
        enqueue_content_export_job(pool, export.id, None, now).await?;
    }

    render_web_export(&call, &perm, &export).await
}

async fn web_destroy_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_web_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope {
        users: vec![UserId(me_id)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "read") && p.grants(c, me, "read_as_admin"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(export) =
        db::find_visible_content_export_for_web(pool, "Course", course.id, me_id, true, id).await?
    else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": { "base": "Export does not exist" } }),
        )));
    };
    // `ContentExport#destroy`: `attachment&.destroy_permanently_plus`, then `save!`
    if let Some(att_id) = export.attachment_id {
        crate::routes::files::purge_generated_attachment(&call, att_id).await?;
    }
    let now = call.ctx.clock.now_naive();
    db::update_content_export(pool, export.id, "deleted", export.settings.as_deref(), now).await?;
    Ok(call.json(json!({ "success": "true" })))
}

/// `require_permission` with `@context = @current_user`: a user may read
/// themself, and `[:read, :read_as_admin]` both hold for them.
async fn web_user_perm(call: &Call) -> Result<Result<(i64, Perm<'_>), Response>, Fallback> {
    if let Some(res) = require_web_user(call)? {
        return Ok(Err(res));
    }
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let scope = GroupScope { users: vec![UserId(me_id)], ..Default::default() };
    let mut perm = Perm::load(call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.facts
                .users
                .get(&UserId(me_id))
                .is_some_and(|u| p.grants(u, me, "read") && p.grants(u, me, "read_as_admin"))
        })
        .await?;
    if !allowed {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok((me_id, perm)))
}

/// `GET|DELETE /dashboard/data_exports/:id`: `content_exports_visible_to`
/// for a user is the exports they made.
async fn web_user_find_action(call: Call, id_raw: String, destroy: bool) -> Outcome {
    let (me_id, perm) = match web_user_perm(&call).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(export) = db::find_visible_content_export_for_web(pool, "User", me_id, me_id, false, id).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": { "base": "Export does not exist" } }),
        )));
    };
    if !destroy {
        return render_web_export(&call, &perm, &export).await;
    }
    // `ContentExport#destroy`: `attachment&.destroy_permanently_plus`, then `save!`
    if let Some(att_id) = export.attachment_id {
        crate::routes::files::purge_generated_attachment(&call, att_id).await?;
    }
    let now = call.ctx.clock.now_naive();
    db::update_content_export(pool, export.id, "deleted", export.settings.as_deref(), now).await?;
    Ok(call.json(json!({ "success": "true" })))
}

/// `POST /dashboard/data_exports`: a `user_data` export of the current user.
async fn web_user_create_action(call: Call) -> Outcome {
    let (me_id, perm) = match web_user_perm(&call).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    if let Some(running) = db::find_running_content_export_for_web(pool, "User", me_id, me_id, false).await? {
        return render_web_export(&call, &perm, &running).await;
    }
    let export = db::insert_content_export(pool, "User", me_id, Some(me_id), "user_data", "created", None, Some(0.0), false, now)
        .await?;
    // `export.export` with no options: `handle_asynchronously` delays the
    // self-call with empty args
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let pm = PerformableMethod::on_record("ContentExport", export.id, "export")
        .sender(canvas_jobs::ruby::Sender::SelfObject)
        .kwarg("synchronous", RubyValue::Bool(true))
        .permanent_fail_cb("fail_with_error!");
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    render_web_export(&call, &perm, &export).await
}
