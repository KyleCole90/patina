//! Batch 4 handlers:
//! - `GET  /api/v1/rubrics/upload_template` (`RubricsApiController#upload_template`)
//! - `GET  /api/v1/{courses,accounts}/{id}/rubrics/upload/{id}/rubrics` (`#rubrics_by_import_id`)
//! - `POST /api/v1/{courses,accounts}/{id}/rubrics/upload` (`#upload`)
//! - `POST /{courses,accounts}/{id}/question_banks/{question_bank_id}/reorder` (`QuestionBanksController#reorder`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::rubrics_upload_tail as rdb;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{
    RubyOptions, enqueue as enqueue_ruby_job,
    shard_id_from_default,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, load_context, opt_i64,
    parse_id, scope_for_context, serialize_user_json, serialize_user_json_in_account,
    unauthorized,
};
use super::rubrics_api::rubric_json_simple;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::file_store::{self, LocalStore};

const MAX_UPLOAD_BODY: usize = usize::MAX;

const TEMPLATE_CSV: &str = "\
Rubric Name,Criteria Name,Criteria Description,Criteria Enable Range,Rating Name,Rating Description,Rating Points,Rating Name,Rating Description,Rating Points,Rating Name,Rating Description,Rating Points\n\
Rubric 1,Criteria 1,Criteria 1 Description,false,Rating 1,Rating 1 Description,2,Rating 2,Rating 2 Description,1,Rating 3,Rating 3 Description,0\n\
Rubric 1,Criteria 2,Criteria 2 Description,false,Criteria 2 Rating 1,Rating Description,1,Criteria 2 Rating 2,Rating 2 Description,1\n";

pub async fn upload_template(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if call.ctx.login.is_none() {
            return Ok(unauthorized(&call));
        }
        let mut resp = (StatusCode::OK, TEMPLATE_CSV).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/csv"),
        );
        resp.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static(
                "attachment; filename=\"import_rubric_template.csv\"; filename*=UTF-8''import_rubric_template.csv",
            ),
        );
        Ok(resp)
    })
    .await
}

pub async fn course_rubrics_by_import_id(
    State(app): State<AppState>,
    Path((course_id, import_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        rubrics_by_import_id(call, ScopeKind::Course, course_id, import_id)
    })
    .await
}

pub async fn account_rubrics_by_import_id(
    State(app): State<AppState>,
    Path((account_id, import_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        rubrics_by_import_id(call, ScopeKind::Account, account_id, import_id)
    })
    .await
}

async fn rubrics_by_import_id(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_import_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm =
        Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm.context_grants(&ctx, me, "manage_rubrics").await? {
        return Ok(unauthorized(&call));
    }

    let import_id = parse_id(&raw_import_id)?;
    let (ct, cid) = ctx.context_pair().expect("only called for a Course or an Account");
    let pool = call.ctx.app.db.default_pool();
    let rows = rdb::rubrics_by_import_id(pool, ct, cid, import_id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(rubric_json_simple(r)?);
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn course_upload(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    upload_dispatch(app, req, ScopeKind::Course, course_id).await
}

pub async fn account_upload(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    upload_dispatch(app, req, ScopeKind::Account, account_id).await
}

async fn upload_dispatch(
    app: AppState,
    req: Request,
    scope: ScopeKind,
    ctx_id: String,
) -> Response {
    api::serve_body(app, req, MAX_UPLOAD_BODY, Some("attachment"), move |call, _, file| async move {
        let context = match load_context(&call, scope, Some(&ctx_id)).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let mut perm =
            Perm::load(&call, scope_for_context(&context, me), &OutcomesRubricsScope::default())
                .await?;
        if !perm.context_grants(&context, me, "manage_rubrics").await? {
            return Ok(unauthorized(&call));
        }

            let pool = call.ctx.app.db.default_pool();
            let (ctx_type, ctx_id_num) = context.context_pair().expect("only called for a Course or an Account");
            let root_account_id = context.root_account_id(call.ctx.domain_root_account.id);
            let now = call.ctx.clock.now_naive();
            let user_id = call.ctx.login.as_ref().map(|l| l.user.id);

        let Some(file) = file else {
            let data = call.params.value("attachment");
            let failure = if matches!(data, None | Some(api::Param::Null)) {
                // `render` does not return. Rails starts the import even
                // when the response has already been set to a 400.
                Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({"message": "No file attached"}),
                )))
            } else {
                super::common::invalid_upload(&call, data, true)
            };
            rdb::create_rubric_import(pool, root_account_id, ctx_type, ctx_id_num, user_id, now)
                .await
                .map_err(Fallback::after_write)?;
            return failure;
        };
        let raw_name = file
            .filename
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("rubric_upload.csv")
            .to_string();
        let ctype = file
            .content_type
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| file_store::mimetype(&raw_name).to_string());

        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let import = rdb::create_rubric_import(
            pool,
            root_account_id,
            ctx_type,
            ctx_id_num,
            user_id,
            now,
        )
        .await?;

        let default_shard = canvas_db::default_shard_id(pool).await?;
        let import_gid = canvas_db::shards::global_id(default_shard, import.id);
        let root_gid = canvas_db::shards::global_id(default_shard, root_account_id);
        let sanitized = file_store::sanitize_filename(&raw_name);
        let display_name = format!("rubric_upload_{import_gid}.csv");
        let uuid = file_store::generate_uuid();
        let md5 = file_store::md5_hex(&file.bytes);
        let ns = format!("account_{root_account_id}");

        let att = fdb::insert_attachment(
            pool,
            &NewAttachment {
                context_type: "RubricImport",
                context_id: import.id,
                root_account_id,
                folder_id: None,
                user_id: None,
                filename: &sanitized,
                display_name: &display_name,
                content_type: &ctype,
                uuid: &uuid,
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&ns),
                size: Some(file.bytes.len() as i64),
                md5: Some(&md5),
                now,
            },
        )
        .await?;

        store
            .write(att.id, &sanitized, &file.bytes)
            .map_err(crate::api::Fallback::after_write)?;

        let import = rdb::finalize_rubric_import(pool, import.id, att.id, now).await?;

        let shard_id = shard_id_from_default(default_shard);
        let job = super::common::import_job(&call, "RubricImport", import.id);
        let opts = RubyOptions {
            strand: Strand::One(format!("RubricImport::run::{root_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        if ctype.contains("text") {
            file_store::enqueue_infer_encoding(&mut conn, att.id, default_shard, now).await?;
        }
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        drop(conn);

        let error_data: Value = match &import.error_data_text {
            Some(t) => serde_json::from_str(t).unwrap_or(Value::Null),
            None => Value::Null,
        };
        let mut m = Map::new();
        m.insert("id".into(), json!(import.id));
        m.insert("root_account_id".into(), json!(import.root_account_id));
        m.insert("workflow_state".into(), Value::String(import.workflow_state));
        m.insert("user_id".into(), opt_i64(import.user_id));
        m.insert("attachment_id".into(), opt_i64(import.attachment_id));
        m.insert("progress".into(), json!(import.progress));
        m.insert("error_count".into(), json!(import.error_count));
        m.insert("error_data".into(), error_data);
        m.insert("created_at".into(), Value::String(iso8601_utc(import.created_at)));
        m.insert("updated_at".into(), Value::String(iso8601_utc(import.updated_at)));
        m.insert("account_id".into(), opt_i64(import.account_id));
        m.insert("course_id".into(), opt_i64(import.course_id));
        if let Some(uid) = import.user_id {
            let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
            let user = match &context {
                ContextObj::Account(a) => {
                    serialize_user_json_in_account(&call, uid, viewer, a.id, &[], &[]).await.map_err(Fallback::after_write)?
                }
                ContextObj::Course(c) => {
                    serialize_user_json(&call, uid, viewer, Some(c.id), &[], &[]).await.map_err(Fallback::after_write)?
                }
                ContextObj::Global => {
                    serialize_user_json(&call, uid, viewer, None, &[], &[]).await.map_err(Fallback::after_write)?
                }
            };
            m.insert("user".into(), user);
        }
        m.insert(
            "attachment".into(),
            json!({
                "id": att.id,
                "filename": sanitized,
                "size": file.bytes.len() as i64,
            }),
        );
        Ok(call.json(Value::Object(m)))
    }).await
}

pub async fn course_question_bank_reorder(
    State(app): State<AppState>,
    Path((course_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        question_bank_reorder(call, ScopeKind::Course, course_id, bank_id)
    })
    .await
}

pub async fn account_question_bank_reorder(
    State(app): State<AppState>,
    Path((account_id, bank_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        question_bank_reorder(call, ScopeKind::Account, account_id, bank_id)
    })
    .await
}

async fn question_bank_reorder(
    call: Call,
    scope: ScopeKind,
    raw_ctx_id: String,
    raw_bank_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&raw_ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let (ct, cid) = ctx.context_pair().expect("only called for a Course or an Account");
    let bank_id = parse_id(&raw_bank_id)?;
    let pool = call.ctx.app.db.default_pool();
    if rdb::find_question_bank_in_context(pool, ct, cid, bank_id)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm =
        Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    let can_read_qb = perm.context_grants(&ctx, me, "read_question_banks").await?;
    let can_edit_asg = perm.context_grants(&ctx, me, "manage_assignments_edit").await?;
    if !(can_read_qb && can_edit_asg) {
        return Ok(unauthorized(&call));
    }

    let Some(order_str) = call.params.get("order") else {
        return Err(Fallback::nil_method("split"));
    };
    if !rdb::question_bank_has_active_question(pool, bank_id).await? {
        return Err(Fallback::nil_method("update_order"));
    }
    let ids: Vec<i64> = order_str
        .split(',')
        .map(|s| s.trim().parse::<i64>().unwrap_or(0))
        .collect();
    rdb::reorder_question_bank_questions(pool, bank_id, &ids).await?;
    Ok(call.json(json!({ "reorder": true })))
}

/// Root `/assessment_questions` (`POST`) and `/assessment_questions/{id}` (`PUT`/`PATCH`/`DELETE`):
/// `AssessmentQuestionsController` has `before_action :require_context`, so without a course/account
/// segment it raises `RecordNotFound` ("Context is required") and `rescue_action_in_public` renders
/// the HTML 404 page (or JSON 404 for XHR).
pub async fn root_assessment_questions_no_context(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    if xhr {
        return api::serve_json(app, req, |call| async move {
            Ok(call.error(ApiError::NotFound))
        })
        .await;
    }
    let (parts, body) = req.into_parts();
    let bytes = match crate::api::read_param_body(&parts, body).await {
        Ok(bytes) => bytes,
        Err(res) => return res,
    };
    crate::page::serve_error_page(app, parts, bytes, |r| async move {
        let shell = if r.ctx.login.is_some() {
            crate::page::Shell::load(&r).await?
        } else {
            crate::page::Shell::load_anonymous(&r).await?
        };
        let mut p = crate::page::Page {
            title: Some("Page Not Found".into()),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>".into(),
            ..Default::default()
        };
        p.env.insert(
            "SENTRY_BOOT_MESSAGE".into(),
            json!("Invalid authenticity token on post"),
        );
        let mut res = crate::page::render(&r, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert("cache-control", HeaderValue::from_static("no-cache"));
        h.remove("pragma");
        Ok(res)
    })
    .await
}
