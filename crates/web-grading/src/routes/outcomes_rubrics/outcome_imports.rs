//! `OutcomeImportsApiController` (`app/controllers/outcome_imports_api_controller.rb`).
//! - `POST /api/v1/accounts/{account_id}/outcome_imports`
//! - `POST /api/v1/accounts/{account_id}/outcome_imports/group/{learning_outcome_group_id}`
//! - `POST /api/v1/courses/{course_id}/outcome_imports`
//! - `POST /api/v1/courses/{course_id}/outcome_imports/group/{learning_outcome_group_id}`
//! - `GET  /api/v1/courses/{course_id}/outcome_imports/{id}`
//! - `GET  /api/v1/accounts/{account_id}/outcome_imports/{id}`
//! - `GET  /api/v1/accounts/{account_id}/outcome_imports/{id}/created_group_ids`
//! - `GET  /api/v1/courses/{course_id}/outcome_imports/{id}/created_group_ids`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::outcomes_rubrics_rows::{self as db, OutcomeImportRow};
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{
    RubyOptions, enqueue as enqueue_ruby_job, shard_id_from_default,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, load_context, opt_time, parse_id,
    scope_for_context, serialize_user_json, serialize_user_json_in_account, unauthorized,
};
use crate::api::{self, ApiError, Call, Fallback};
use crate::file_store::{self, LocalStore};
use crate::AppState;

const MAX_IMPORT_UPLOAD_BODY: usize = usize::MAX;

pub async fn account_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    create_dispatch(app, req, ScopeKind::Account, account_id, None).await
}

pub async fn account_create_group(
    State(app): State<AppState>,
    Path((account_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    create_dispatch(app, req, ScopeKind::Account, account_id, Some(group_id)).await
}

pub async fn course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    create_dispatch(app, req, ScopeKind::Course, course_id, None).await
}

pub async fn course_create_group(
    State(app): State<AppState>,
    Path((course_id, group_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    create_dispatch(app, req, ScopeKind::Course, course_id, Some(group_id)).await
}

pub async fn course_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Course, course_id, id)).await
}

pub async fn account_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show(call, ScopeKind::Account, account_id, id)).await
}

pub async fn account_created_group_ids(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        created_group_ids(call, ScopeKind::Account, account_id, id)
    })
    .await
}

pub async fn course_created_group_ids(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        created_group_ids(call, ScopeKind::Course, course_id, id)
    })
    .await
}

async fn resolve_import(
    call: &Call,
    ctx: &ContextObj,
    raw_import_id: &str,
) -> Result<Result<OutcomeImportRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (ct, cid) = ctx.context_pair().expect("only called for a Course or an Account");
    let latest_id = match ctx {
        ContextObj::Account(a) => a.latest_outcome_import_id,
        ContextObj::Course(c) => c.latest_outcome_import_id,
        ContextObj::Global => None,
    };

    if raw_import_id == "latest" {
        let Some(id) = latest_id else {
            return Ok(Err(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "ActiveRecord::RecordNotFound" }),
            ))));
        };
        let Some(row) = db::find_outcome_import(pool, ct, cid, id).await? else {
            return Ok(Err(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "ActiveRecord::RecordNotFound" }),
            ))));
        };
        return Ok(Ok(row));
    }

    let id = parse_id(raw_import_id)?;
    let Some(row) = db::find_outcome_import(pool, ct, cid, id).await? else {
        let msg = format!(
            "Couldn't find OutcomeImport with 'id'={raw_import_id} [WHERE \"outcome_imports\".\"context_id\" = $1 AND \"outcome_imports\".\"context_type\" = $2]"
        );
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": msg }),
        ))));
    };
    Ok(Ok(row))
}

async fn show(call: Call, scope: ScopeKind, ctx_id: String, import_id: String) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["import_outcomes", "manage_outcomes"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let import = match resolve_import(&call, &ctx, &import_id).await? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };

    let pool = call.ctx.app.db.default_pool();
    let body = serialize_outcome_import(&call, &ctx, &import).await?;
    let _ = pool;
    Ok(call.json(body))
}

async fn serialize_outcome_import(
    call: &Call,
    ctx: &ContextObj,
    import: &OutcomeImportRow,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let errs = db::outcome_import_errors(pool, import.id).await?;
    let processing_errors: Vec<Value> = errs
        .into_iter()
        .map(|e| json!([e.row, e.message]))
        .collect();
    let data_val: Value = match &import.data_text {
        Some(t) => serde_json::from_str(t).unwrap_or(Value::Null),
        None => Value::Null,
    };

    let mut m = Map::new();
    m.insert("id".into(), json!(import.id));
    m.insert("created_at".into(), Value::String(iso8601_utc(import.created_at)));
    m.insert("ended_at".into(), opt_time(import.ended_at));
    m.insert("updated_at".into(), Value::String(iso8601_utc(import.updated_at)));
    m.insert(
        "progress".into(),
        import.progress.map(|p| json!(p)).unwrap_or(Value::Null),
    );
    m.insert("workflow_state".into(), Value::String(import.workflow_state.clone()));
    m.insert("data".into(), data_val);
    m.insert("processing_errors".into(), Value::Array(processing_errors));
    if let Some(uid) = import.user_id {
        let user = match ctx {
            ContextObj::Account(a) => {
                serialize_user_json_in_account(call, uid, None, a.id, &[], &[]).await?
            }
            ContextObj::Course(c) => {
                serialize_user_json(call, uid, None, Some(c.id), &[], &[]).await?
            }
            ContextObj::Global => serialize_user_json(call, uid, None, None, &[], &[]).await?,
        };
        m.insert("user".into(), user);
    }
    Ok(Value::Object(m))
}

async fn create_dispatch(
    app: AppState,
    req: Request,
    scope: ScopeKind,
    ctx_id: String,
    group_id: Option<String>,
) -> Response {
    let (mut parts, body) = req.into_parts();
    let ct = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    // PreventNonMultipartParse preserves non-JSON, non-multipart
    // bodies as bytes, including application/x-www-form-urlencoded.
    let lower = ct.to_ascii_lowercase();
    if !lower.starts_with("multipart/form-data") && !lower.starts_with("application/json") {
        parts.headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/octet-stream"),
        );
    }
    let facts_parts = parts.clone();
    let req = Request::from_parts(parts, body);
    api::serve_body(app, req, MAX_IMPORT_UPLOAD_BODY, Some("attachment"), move |call, bytes, file| async move {
        let parsed_body = if lower.starts_with("application/json") { bytes.as_ref() } else { &[] };
        let facts = crate::rescue::RequestFacts::with_body(&facts_parts, parsed_body);
        let context = match load_context(&call, scope, Some(&ctx_id)).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let mut perm =
            Perm::load(&call, scope_for_context(&context, me), &OutcomesRubricsScope::default())
                .await?;
        if !perm.context_grants(&context, me, "import_outcomes").await? {
            return Ok(unauthorized(&call));
        }

        let import_type = call.params.get("import_type")
            .filter(|s| !s.is_empty())
            .unwrap_or("instructure_csv");
        if import_type != "instructure_csv" {
            let (ct, cid) = context.context_pair().unwrap();
            let ctx_key = if ct == "Course" { "course_id" } else { "account_id" };
            let mut pp: Vec<(&str, &str)> = vec![(ctx_key, &ctx_id)];
            if let Some(gid) = group_id.as_deref() {
                pp.push(("learning_outcome_group_id", gid));
            }
            let act = crate::rescue::Action {
                controller: "outcome_imports_api",
                action: "create",
                path_params: &pp,
                format_json: true,
                context: Some((ct, cid)),
            };
            let raised = crate::rescue::Raised {
                class: "RuntimeError",
                message: "invalid import type parameter",
            };
            return crate::rescue::api_error(&call, &facts, &act, &raised).await;
        }

        let learning_outcome_group_id = match group_id
            .as_deref()
            .or_else(|| call.params.get("learning_outcome_group_id"))
        {
            Some(raw) if !raw.is_empty() => Some(parse_id(raw)?),
            _ => None,
        };

        struct UploadPayload {
            raw_filename: String,
            content_type: String,
            bytes: Vec<u8>,
        }
        let pool = call.ctx.app.db.default_pool();
        let (ctx_type, ctx_id_num) = context.context_pair().expect("only called for a Course or an Account");
        let root_account_id = context.root_account_id(call.ctx.domain_root_account.id);
        let now = call.ctx.clock.now_naive();
        let user_id = call.ctx.login.as_ref().map(|l| l.user.id);

        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        // With an extension, body_file returns the value of its final
        // set_file_attributes call (the MIME string), not request.body.
        let mime = call.params.get("extension").map(|ext| api::Param::Str(file_store::mimetype(&format!("outcome_import.{ext}")).to_string()));
        let payload = if let Some(file) = file {
            let raw_name = file
                .filename
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("outcome_import.csv")
                .to_string();
            let ctype = file
                .content_type
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| file_store::mimetype(&raw_name).to_string());
            UploadPayload {
                raw_filename: raw_name,
                content_type: ctype,
                bytes: file.bytes.clone(),
            }
        } else if let Some(value) = call.params.value("attachment").or(mime.as_ref()) {
            crate::after_write::note_context(ctx_type, ctx_id_num);
            let failure = super::common::invalid_upload(&call, Some(value), true);
            writes::create_outcome_import(
                pool,
                ctx_type,
                ctx_id_num,
                learning_outcome_group_id,
                import_type,
                user_id,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            if matches!(value, api::Param::Str(s) if !s.trim().is_empty()) {
                let key = if ctx_type == "Course" { "course_id" } else { "account_id" };
                let mut pp = vec![(key, ctx_id.as_str())];
                if let Some(gid) = group_id.as_deref() {
                    pp.push(("learning_outcome_group_id", gid));
                }
                let act = crate::rescue::Action {
                    controller: "outcome_imports_api",
                    action: "create",
                    path_params: &pp,
                    format_json: true,
                    context: Some((ctx_type, ctx_id_num)),
                };
                let raised = crate::rescue::Raised {
                    class: "NoMethodError",
                    message: "undefined method 'rewind' for an instance of String",
                };
                return crate::rescue::api_error(&call, &facts, &act, &raised).await.map_err(Fallback::after_write);
            }
            return failure;
        } else {
            for part in ct.split(';').skip(1) {
                if let Some((k, v)) = part.trim().split_once('=') {
                    if k.trim().eq_ignore_ascii_case("charset") {
                        let val = v.trim().trim_matches('"');
                        if !val.is_empty() && !val.eq_ignore_ascii_case("utf-8") {
                            return Ok(call.error(ApiError::Json(
                                StatusCode::BAD_REQUEST,
                                json!({ "error": "Invalid content type, UTF-8 required" }),
                            )));
                        }
                    }
                }
            }
            let media_type = ct
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let ext = match media_type.as_str() {
                "text/plain" | "text/csv" => "csv",
                _ => "csv",
            };
            let fname = format!("outcome_import.{ext}");
            let ctype = if media_type.is_empty() {
                "application/x-www-form-urlencoded".to_string()
            } else {
                media_type
            };
            UploadPayload {
                raw_filename: fname,
                content_type: ctype,
                bytes: bytes.to_vec(),
            }
        };

        let import = writes::create_outcome_import(
            pool,
            ctx_type,
            ctx_id_num,
            learning_outcome_group_id,
            import_type,
            user_id,
            now,
        )
        .await?;

        let default_shard = canvas_db::default_shard_id(pool).await?;
        let import_gid = canvas_db::shards::global_id(default_shard, import.id);
        let root_gid = canvas_db::shards::global_id(default_shard, root_account_id);
        let sanitized = file_store::sanitize_filename(&payload.raw_filename);
        let display_name = format!("outcome_upload_{import_gid}.csv");
        let uuid = file_store::generate_uuid();
        let md5 = file_store::md5_hex(&payload.bytes);
        let ns = format!("account_{root_account_id}");

        let att = fdb::insert_attachment(
            pool,
            &NewAttachment {
                context_type: "OutcomeImport",
                context_id: import.id,
                root_account_id,
                folder_id: None,
                user_id: None,
                filename: &sanitized,
                display_name: &display_name,
                content_type: &payload.content_type,
                uuid: &uuid,
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&ns),
                size: Some(payload.bytes.len() as i64),
                md5: Some(&md5),
                now,
            },
        )
        .await?;

        store
            .write(att.id, &sanitized, &payload.bytes)
            .map_err(crate::api::Fallback::after_write)?;

        let import = writes::finalize_outcome_import(pool, import.id, att.id, now).await?;

        let shard_id = shard_id_from_default(default_shard);
        let job = super::common::import_job(&call, "OutcomeImport", import.id);
        let opts = RubyOptions {
            strand: Strand::One(format!("OutcomeImport::run::{root_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        if payload.content_type.contains("text") {
            file_store::enqueue_infer_encoding(&mut conn, att.id, default_shard, now).await?;
        }
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        drop(conn);

        let body = serialize_outcome_import(&call, &context, &import).await.map_err(Fallback::after_write)?;
        Ok(call.json(body))
    }).await
}

async fn created_group_ids(
    call: Call,
    scope: ScopeKind,
    ctx_id: String,
    import_id: String,
) -> Outcome {
    let ctx = match load_context(&call, scope, Some(&ctx_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["import_outcomes", "manage_outcomes"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let import = match resolve_import(&call, &ctx, &import_id).await? {
        Ok(i) => i,
        Err(res) => return Ok(res),
    };

    if import.workflow_state == "failed" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Import has failed" }),
        )));
    }
    if import.workflow_state != "succeeded" {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Import is still being processed" }),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    let ids = db::created_group_ids_for_import(pool, import.id).await?;
    let out: Vec<Value> = ids.into_iter().map(|id| Value::String(id.to_string())).collect();
    Ok(call.json(Value::Array(out)))
}
