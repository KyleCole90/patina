//! `OutcomeImportsApiController` (`app/controllers/outcome_imports_api_controller.rb`).
//! - `POST /api/v1/accounts/{account_id}/outcome_imports`
//! - `POST /api/v1/accounts/{account_id}/outcome_imports/group/{learning_outcome_group_id}`
//! - `POST /api/v1/courses/{course_id}/outcome_imports`
//! - `POST /api/v1/courses/{course_id}/outcome_imports/group/{learning_outcome_group_id}`
//! - `GET  /api/v1/courses/{course_id}/outcome_imports/{id}`
//! - `GET  /api/v1/accounts/{account_id}/outcome_imports/{id}`
//! - `GET  /api/v1/accounts/{account_id}/outcome_imports/{id}/created_group_ids`
//! - `GET  /api/v1/courses/{course_id}/outcome_imports/{id}/created_group_ids`

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::outcomes_rubrics_rows::{self as db, OutcomeImportRow};
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{
    PerformableMethod, RubyJob, RubyOptions, enqueue as enqueue_ruby_job, shard_id_from_default,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, load_context, opt_time, parse_id,
    scope_for_context, serialize_user_json, serialize_user_json_in_account, unauthorized,
};
use crate::api::{self, ApiError, Call, Encoding, Fallback, Params};
use crate::ctx::{Ctx, CtxError};
use crate::file_store::{self, LocalStore};
use crate::{AppState, proxy};

const MAX_IMPORT_UPLOAD_BODY: usize = 32 * 1024 * 1024;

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
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_IMPORT_UPLOAD_BODY).await else {
        return proxy::forward_parts(&app, parts, Body::empty(), "outcome_import body too large").await;
    };
    let ctx = match Ctx::build(&app, &parts).await {
        Ok(c) => c,
        Err(CtxError::Unsupported(why)) => {
            return proxy::forward_parts(&app, parts, Body::from(bytes), why).await;
        }
        Err(e) => return e.into_response(),
    };
    if ctx.session.as_ref().is_some_and(|s| s.pending_otp) {
        return proxy::forward_parts(&app, parts, Body::from(bytes), "check_pending_otp").await;
    }
    let enc = Encoding::from_headers(&parts.headers);
    let mut params = Params::from_query(parts.uri.query().unwrap_or(""));
    let h = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let ct = h("content-type").unwrap_or("").to_string();
    let ct_lower = ct.to_ascii_lowercase();
    let is_multipart = ct_lower.starts_with("multipart/form-data");
    let is_json = ct_lower.starts_with("application/json");

    let mut multipart_form = None;
    if is_json && !bytes.is_empty() {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
            params = params.with_json(map);
        }
    } else if is_multipart {
        if let Some(form) = file_store::parse_multipart(&ct, &bytes) {
            multipart_form = Some(form);
        } else {
            return proxy::forward_parts(
                &app,
                parts,
                Body::from(bytes),
                "outcome_import multipart parse",
            )
            .await;
        }
    }

    let form_csrf = multipart_form.as_ref().and_then(|f| f.field("authenticity_token"));
    let submitted = [params.get("authenticity_token"), form_csrf, h("x-csrf-token")];
    if !submitted.iter().any(|t| ctx.csrf.accepts(*t)) {
        return proxy::forward_parts(&app, parts, Body::from(bytes), "CSRF token").await;
    }
    let facts = crate::rescue::RequestFacts::new(&parts);
    let scheme = h("x-forwarded-proto").unwrap_or("http");
    let host = h("host").unwrap_or("localhost");
    let call = Call {
        ctx,
        params,
        enc,
        origin: format!("{scheme}://{host}"),
    };

    let outcome: Outcome = async {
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

        let mp_field = |name: &str| -> Option<&str> {
            call.params
                .get(name)
                .or_else(|| multipart_form.as_ref().and_then(|f| f.field(name)))
        };
        let import_type = mp_field("import_type")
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
            .or_else(|| mp_field("learning_outcome_group_id"))
        {
            Some(raw) if !raw.is_empty() => Some(parse_id(raw)?),
            _ => None,
        };

        struct UploadPayload {
            raw_filename: String,
            content_type: String,
            bytes: Vec<u8>,
        }
        let payload = if is_multipart {
            let Some(file) = multipart_form
                .as_ref()
                .and_then(|f| f.file.as_ref())
                .filter(|f| f.field_name == "attachment")
            else {
                return Err(Fallback("outcome_import non-file multipart attachment"));
            };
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
        } else if call.params.has("attachment") {
            return Err(Fallback("outcome_import non-multipart attachment param"));
        } else if let Some(ext) = mp_field("extension").filter(|s| !s.is_empty()) {
            let fname = format!("outcome_import.{ext}");
            let ctype = file_store::mimetype(&fname).to_string();
            UploadPayload {
                raw_filename: fname,
                content_type: ctype,
                bytes: bytes.to_vec(),
            }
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

        let store = LocalStore::from_env(call.ctx.app.test_mode)?;
        let pool = call.ctx.app.db.default_pool();
        let (ctx_type, ctx_id_num) = context
            .context_pair()
            .expect("only called for a Course or an Account");
        let root_account_id = context.root_account_id(call.ctx.domain_root_account.id);
        let now = call.ctx.clock.now_naive();
        let user_id = call.ctx.login.as_ref().map(|l| l.user.id);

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
        let import_gid = default_shard * 10_000_000_000_000 + import.id;
        let root_gid = default_shard * 10_000_000_000_000 + root_account_id;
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
        let job = RubyJob::PerformableMethod(PerformableMethod::on_record(
            "OutcomeImport",
            import.id,
            "run",
        ));
        let opts = RubyOptions {
            strand: Strand::One(format!("OutcomeImport::run::{root_gid}")),
            shard_id,
            ..RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        enqueue_ruby_job(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        drop(conn);

        let body = serialize_outcome_import(&call, &context, &import).await.map_err(Fallback::after_write)?;
        Ok(call.json(body))
    }
    .await;

    match outcome {
        Ok(res) => res,
        Err(Fallback(why)) => proxy::forward_parts(&app, parts, Body::from(bytes), why).await,
    }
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
