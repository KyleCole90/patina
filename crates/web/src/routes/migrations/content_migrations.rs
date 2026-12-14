//! `ContentMigrationsController` API routes:
//! - `GET /api/v1/{courses,accounts,groups,users}/:id/content_migrations` (`index`)
//! - `POST /api/v1/{courses,accounts,groups,users}/:id/content_migrations` (`create`)
//! - `GET /api/v1/{courses,accounts,groups,users}/:id/content_migrations/migrators` (`available_migrators`)
//! - `GET /api/v1/{courses,accounts,groups,users}/:id/content_migrations/:id` (`show`)
//! - `PUT /api/v1/{courses,accounts,groups,users}/:id/content_migrations/:id` (`update`)
//! - `GET /api/v1/{courses,accounts,groups,users}/:id/content_migrations/:id/selective_data` (`content_list`)
//! - `GET /api/v1/courses/:course_id/content_migrations/:id/asset_id_mapping` (`asset_id_mapping`)

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use canvas_core::yaml::{RubyValue, Value as YVal};
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as db, ContentMigrationRow, MigrationCourseRow, NewContentMigration};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::{
    GRANULAR_FILE_PERMS, GRANULAR_MANAGE_COURSE_CONTENT, MIGRATION_PLUGINS, MigContext, Outcome,
    Perm, bad_request_msg, cc_create_key, encode_hwia, find_migration_plugin, generate_uuid,
    hash_get, hash_set_str, iso8601, iso8601_opt, load_context, not_found, page_bounds,
    param_as_str, param_to_boolean, param_to_json, param_to_ruby_value, find_param, parse_yaml_doc,
    plugin_title, process_copy_params, queue_content_migration, require_user, resolve_course,
    ruby_truthy, unauthorized, uniq_i64, with_links, yaml_hash_entries, yaml_to_json, yval_truthy,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param, Params};
use crate::auth::Source;
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Courses
        .route(
            "/api/v1/courses/{course_id}/content_migrations/migrators",
            ported(get(course_migrators)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations/migrators.json",
            ported(get(course_migrators)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations",
            ported(get(course_index).post(course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations.json",
            ported(get(course_index).post(course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations/{id}",
            ported(get(course_show).put(course_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations/{id}/selective_data",
            ported(get(course_selective_data)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations/{id}/asset_id_mapping",
            ported(get(asset_id_mapping)),
        )
        // Accounts
        .route(
            "/api/v1/accounts/{account_id}/content_migrations/migrators",
            ported(get(account_migrators)),
        )
        .route(
            "/api/v1/accounts/{account_id}/content_migrations",
            ported(get(account_index).post(account_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/content_migrations/{id}",
            ported(get(account_show).put(account_update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/content_migrations/{id}/selective_data",
            ported(get(account_selective_data)),
        )
        // Groups
        .route(
            "/api/v1/groups/{group_id}/content_migrations/migrators",
            ported(get(group_migrators)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_migrations",
            ported(get(group_index).post(group_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_migrations/{id}",
            ported(get(group_show).put(group_update)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_migrations/{id}/selective_data",
            ported(get(group_selective_data)),
        )
        // Users
        .route(
            "/api/v1/users/{user_id}/content_migrations/migrators",
            ported(get(user_migrators)),
        )
        .route(
            "/api/v1/users/{user_id}/content_migrations",
            ported(get(user_index).post(user_create)),
        )
        .route(
            "/api/v1/users/{user_id}/content_migrations/{id}",
            ported(get(user_show).put(user_update)),
        )
        .route(
            "/api/v1/users/{user_id}/content_migrations/{id}/selective_data",
            ported(get(user_selective_data)),
        )
}

async fn course_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Course", id)).await
}
async fn account_index(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Account", id)).await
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
async fn account_show(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Account", cid, id)).await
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
async fn account_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "Account", id)).await
}
async fn group_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "Group", id)).await
}
async fn user_create(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, "User", id)).await
}

async fn course_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Course", cid, id)).await
}
async fn account_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Account", cid, id)).await
}
async fn group_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Group", cid, id)).await
}
async fn user_update(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "User", cid, id)).await
}

async fn course_migrators(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| migrators_action(call, "Course", id)).await
}
async fn account_migrators(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| migrators_action(call, "Account", id)).await
}
async fn group_migrators(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| migrators_action(call, "Group", id)).await
}
async fn user_migrators(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| migrators_action(call, "User", id)).await
}

async fn course_selective_data(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| selective_data_action(call, "Course", cid, id)).await
}
async fn account_selective_data(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| selective_data_action(call, "Account", cid, id)).await
}
async fn group_selective_data(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| selective_data_action(call, "Group", cid, id)).await
}
async fn user_selective_data(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| selective_data_action(call, "User", cid, id)).await
}

async fn asset_id_mapping(State(app): State<AppState>, Path((cid, id)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| asset_id_mapping_action(call, cid, id)).await
}

// ---------------------------------------------------------------------------
// Helpers: pre_processing timeout & ContentMigration JSON serializer
// ---------------------------------------------------------------------------

// write-safety: fails a stuck migration; Rails' rerun finds it failed
pub(super) async fn check_pre_processing_timeout(
    pool: &canvas_db::PgPool,
    cm: &mut ContentMigrationRow,
    now: chrono::NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    if cm.workflow_state == "pre_processing" && cm.updated_at + TimeDelta::hours(1) < now {
        // write-safety: timeout issue deduped; Rails' rerun finds it failed
        db::insert_migration_issue_dedup(
            pool,
            cm.id,
            "error",
            "The file upload process timed out.",
            None,
            None,
            now,
        )
        .await?;
        let ms = parse_yaml_doc(cm.migration_settings.as_deref());
        let skip_progress = ms.as_ref().is_some_and(|v| yval_truthy(v.get("skip_job_progress")));
        if !skip_progress {
            let progs = db::find_progress_by_contexts(pool, "ContentMigration", &[cm.id]).await?;
            if let Some(p) = progs.get(&cm.id) {
                db::fail_progress(pool, p.id, now).await?;
            }
        }
        let finished_at = cm.finished_at.or(Some(now));
        // write-safety: timeout issue deduped; Rails' rerun finds it failed
        *cm = db::update_content_migration(
            pool,
            cm.id,
            "failed",
            cm.migration_settings.as_deref(),
            cm.started_at,
            finished_at,
            cm.source_course_id,
            cm.attachment_id,
            cm.progress,
            now,
        )
        .await?;
        if let Some(ref ct) = cm.context_type {
            db::unblock_next_queued_migration(pool, ct, cm.context_id, now).await?;
        }
    }
    Ok(())
}

pub(super) async fn serialize_content_migrations(
    call: &Call,
    perm: &mut Perm<'_>,
    migrations: &[ContentMigrationRow],
    preflight_json: Option<Value>,
    includes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let me_uid = me.map(UserId);
    let sa = perm.site_admin;
    let is_site_admin = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me_uid, "read"))
        .await?;
    serialize_content_migrations_core(
        &call.ctx.app,
        &perm.env,
        sa,
        call.ctx.domain_root_account.id,
        me,
        is_site_admin,
        &call.origin,
        call.ctx.clock.now_naive(),
        migrations,
        preflight_json,
        includes,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn serialize_content_migrations_core(
    app: &AppState,
    flag_env: &canvas_flags::Env<'_>,
    site_admin: i64,
    domain_root_id: i64,
    me: Option<i64>,
    is_site_admin: bool,
    origin: &str,
    now: chrono::NaiveDateTime,
    migrations: &[ContentMigrationRow],
    preflight_json: Option<Value>,
    includes: &[&str],
) -> Result<Vec<Value>, Fallback> {
    let pool = app.db.default_pool();
    let include_audit = is_site_admin || includes.contains(&"audit_info");
    let disable_verified = match canvas_flags::Target::load(flag_env, ContextRef::Account(site_admin)).await? {
        Some(t) => flag_env.feature_enabled(&t, "disable_verified_content_export_links").await?,
        None => false,
    };
    let expire_days: i64 = db::setting_value(pool, "content_migrations_expire_after_days")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);

    let mig_ids: Vec<i64> = migrations.iter().map(|m| m.id).collect();
    let issue_counts = db::count_migration_issues_by_migration(pool, &mig_ids).await?;
    let progresses = db::find_progress_by_contexts(pool, "ContentMigration", &mig_ids).await?;

    // Collect source courses & attachments needed
    let mut source_ids = Vec::new();
    let mut att_ids = Vec::new();
    let parsed_ms: Vec<Option<YVal>> = migrations
        .iter()
        .map(|m| parse_yaml_doc(m.migration_settings.as_deref()))
        .collect();

    for (m, ms) in migrations.iter().zip(parsed_ms.iter()) {
        if let Some(sc_id) = m.source_course_id.or_else(|| {
            ms.as_ref().and_then(|v| {
                v.get("source_course_id").and_then(|sv| match sv {
                    YVal::Int(n) => Some(*n),
                    YVal::Str(s) => s.parse().ok(),
                    _ => None,
                })
            })
        }) {
            source_ids.push(sc_id);
        }
        if preflight_json.is_none() {
            if let Some(aid) = m.attachment_id {
                let expired = expire_days > 0 && m.created_at < now - TimeDelta::days(expire_days);
                if !expired {
                    att_ids.push(aid);
                }
            }
        }
    }

    let source_courses: HashMap<i64, MigrationCourseRow> =
        db::courses_by_ids(pool, &uniq_i64(source_ids))
            .await?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();

    // Load attachment rows once if any needed
    let att_ids = uniq_i64(att_ids);
    let att_ctx = if !att_ids.is_empty() {
        let need = AttachmentNeed {
            attachments: att_ids.clone(),
            now: Some(now),
            ..AttachmentNeed::default()
        };
        let arows = AttachmentRows::load(pool, &need, domain_root_id).await?;
        let fscope = arows.policy_scope(me, domain_root_id);
        let facts = load_files(pool, &fscope).await?;
        Some((arows, facts))
    } else {
        None
    };

    let mut out = Vec::with_capacity(migrations.len());
    for (idx, m) in migrations.iter().enumerate() {
        let ms = parsed_ms[idx].as_ref();
        let import_immediately = ms.is_some_and(|v| yval_truthy(v.get("import_immediately")));

        let raw_wf = m.workflow_state.as_str();
        let wf = if raw_wf == "created" {
            "pre_processing"
        } else if raw_wf == "pre_process_error" {
            "failed"
        } else if raw_wf == "exported" && !import_immediately {
            "waiting_for_select"
        } else if matches!(raw_wf, "exporting" | "importing" | "exported") {
            "running"
        } else if raw_wf == "imported" {
            "completed"
        } else {
            raw_wf
        };

        let mut obj = Map::new();
        obj.insert("id".into(), json!(m.id));
        obj.insert("user_id".into(), json!(m.user_id));
        obj.insert("workflow_state".into(), json!(wf));
        obj.insert("started_at".into(), iso8601_opt(m.started_at));
        obj.insert("finished_at".into(), iso8601_opt(m.finished_at));
        let mtype_str = m.migration_type.clone().or_else(|| {
            // `migration_settings["migration_type"]`: a plain Hash saved with
            // symbol keys misses, so only string keys count.
            ms.and_then(|v| v.as_hash())
                .and_then(|h| {
                    h.iter().find_map(|(k, v)| match k {
                        YVal::Str(k) if k == "migration_type" => v.as_str(),
                        _ => None,
                    })
                })
                .map(str::to_string)
        });
        obj.insert("migration_type".into(), json!(mtype_str));
        obj.insert("created_at".into(), json!(iso8601(m.created_at)));
        obj.insert(
            "migration_issues_url".into(),
            json!(format!(
                "{origin}/api/v1/courses/{}/content_migrations/{}/migration_issues",
                m.context_id, m.id
            )),
        );
        obj.insert(
            "migration_issues_count".into(),
            json!(issue_counts.get(&m.id).copied().unwrap_or(0)),
        );

        let for_course_copy = matches!(
            mtype_str.as_deref(),
            Some("course_copy_importer") | Some("master_course_import")
        );
        let import_qn = ms.is_some_and(|v| yval_truthy(v.get("import_quizzes_next")));
        let qn_mig = if import_qn && m.context_type.as_deref() == Some("Course") {
            match canvas_flags::Target::load(flag_env, ContextRef::Course(m.context_id)).await? {
                Some(t) => flag_env.feature_enabled(&t, "quizzes_next").await?,
                None => false,
            }
        } else {
            false
        };
        let include_att = !for_course_copy || qn_mig;
        let expired = expire_days > 0 && m.created_at < now - TimeDelta::days(expire_days);

        if let Some(ref pf) = preflight_json {
            obj.insert("pre_attachment".into(), pf.clone());
        } else if let (Some(aid), Some((arows, facts))) = (m.attachment_id, att_ctx.as_ref()) {
            if !expired && include_att && arows.attachments.contains_key(&aid) {
                let mut pf_flags = PolicyFlags::new(&app.flags);
                let url_opts = AttachmentUrlOpts::default();
                let opts = AttachmentOpts {
                    can_view_hidden_files: Some(true),
                    omit_verifier_in_app: disable_verified,
                    ..AttachmentOpts::default()
                };
                let att_val = pf_flags
                    .settle(flag_env, |features| {
                        let p = Policy::new(facts, features, now);
                        attachment_json(
                            &p,
                            arows,
                            me,
                            domain_root_id,
                            origin,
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

        let sc_id = m.source_course_id.or_else(|| {
            ms.and_then(|v| {
                v.get("source_course_id").and_then(|sv| match sv {
                    YVal::Int(n) => Some(*n),
                    YVal::Str(s) => s.parse().ok(),
                    _ => None,
                })
            })
        });
        if let Some(source) = sc_id.and_then(|id| source_courses.get(&id)) {
            if Some(source.root_account_id) == m.root_account_id {
                obj.insert(
                    "settings".into(),
                    json!({
                        "source_course_id": source.id,
                        "source_course_name": source.name,
                        "source_course_html_url": format!("{origin}/courses/{}", source.id),
                    }),
                );
            }
        }

        if let Some(p) = progresses.get(&m.id) {
            obj.insert(
                "progress_url".into(),
                json!(format!("{origin}/api/v1/progress/{}", p.id)),
            );
        }

        if let Some(title) = plugin_title(mtype_str.as_deref()) {
            obj.insert("migration_type_title".into(), json!(title));
        }

        if include_audit {
            let ms_json = ms.map(yaml_to_json).unwrap_or_else(|| json!({}));
            let prog_val = if m.workflow_state == "created" {
                Value::Null
            } else {
                let mut mp = m.progress.unwrap_or(0.0);
                if for_course_copy {
                    mp *= 0.6;
                    if let Some(ce) = db::find_content_export_for_migration(
                        pool,
                        m.id,
                        m.source_course_id,
                        m.attachment_id,
                    )
                    .await?
                    {
                        mp += ce.progress.unwrap_or(0.0) * 0.4;
                    }
                }
                json!(mp)
            };
            obj.insert(
                "audit_info".into(),
                json!({
                    "id": m.id,
                    "user_id": m.user_id,
                    "migration_settings": ms_json,
                    "started_at": iso8601_opt(m.started_at),
                    "finished_at": iso8601_opt(m.finished_at),
                    "created_at": iso8601(m.created_at),
                    "updated_at": iso8601(m.updated_at),
                    "progress": prog_val,
                    "context_type": m.context_type,
                    "source_course_id": m.source_course_id,
                    "migration_type": mtype_str,
                }),
            );
        }

        out.push(Value::Object(obj));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Actions: index, show, available_migrators
// ---------------------------------------------------------------------------

async fn index_action(call: Call, kind: &str, ctx_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // `Folder.root_folders(@context)` — ensure course/context root folder exists
    canvas_db::files_store::get_or_create_root_folder(pool, ctx.context_type(), ctx.id(), ctx.root_account_id(), now)
        .await?;

    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (mut rows, total) =
        db::list_content_migrations(pool, ctx.context_type(), ctx.id(), limit, offset).await?;
    for r in &mut rows {
        check_pre_processing_timeout(pool, r, now).await?;
    }
    // Reject `hide_from_index`
    rows.retain(|m| {
        !parse_yaml_doc(m.migration_settings.as_deref())
            .is_some_and(|v| yval_truthy(v.get("hide_from_index")))
    });

    let items = serialize_content_migrations(&call, &mut perm, &rows, None, &[]).await?;
    let url = format!("{}/api/v1/courses/{}/content_migrations", call.origin, ctx.id());
    Ok(with_links(&call, call.json(Value::Array(items)), &url, total))
}

async fn show_action(call: Call, kind: &str, ctx_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut cm) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), id).await? else {
        return Ok(not_found(&call));
    };
    check_pre_processing_timeout(pool, &mut cm, call.ctx.clock.now_naive()).await?;
    let includes = call.params.array("include");
    let inc_refs: Vec<&str> = includes.iter().map(String::as_str).collect();
    let mut list = serialize_content_migrations(&call, &mut perm, &[cm], None, &inc_refs).await?;
    Ok(call.json(list.pop().unwrap()))
}

async fn migrators_action(call: Call, kind: &str, ctx_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let ct = ctx.context_type();
    let list: Vec<Value> = MIGRATION_PLUGINS
        .iter()
        .filter(|p| !p.hidden && p.valid_contexts.contains(&ct))
        .map(|p| {
            json!({
                "type": p.id,
                "requires_file_upload": p.requires_file_upload,
                "name": p.select_text,
                "required_settings": p.required_settings,
            })
        })
        .collect();

    let instui = perm
        .feature_enabled(ContextRef::Account(perm.site_admin), "instui_for_import_page")
        .await?;
    if instui {
        let pool = call.ctx.app.db.default_pool();
        let account_chain = |id: i64| async move {
            Ok::<_, Fallback>(canvas_db::accounts_rows::account_chain(pool, id).await?.into_iter().map(|a| a.id).collect::<Vec<i64>>())
        };
        // `contexts_to_search`: a group searches itself, then its context's
        let (course, chain, root) = match &ctx {
            MigContext::Course(c) => (Some(c.id), account_chain(c.account_id).await?, c.root_account_id),
            MigContext::Account(a) => (None, account_chain(a.id).await?, a.root_account_id.unwrap_or(a.id)),
            MigContext::Group(g) => {
                let root = g.root_account_id.unwrap_or(call.ctx.domain_root_account.id);
                match (g.context_type.as_deref(), g.context_id) {
                    (Some("Course"), Some(cid)) => match db::course_by_id(pool, cid).await? {
                        Some(c) => (Some(cid), account_chain(c.account_id).await?, root),
                        None => (Some(cid), Vec::new(), root),
                    },
                    (Some("Account"), Some(aid)) => (None, account_chain(aid).await?, root),
                    _ => (None, Vec::new(), root),
                }
            }
            MigContext::User(_) => (None, Vec::new(), call.ctx.domain_root_account.id),
        };
        // the scope's `best_unicode_collation_key` and `label_for` read `I18n.locale`
        let course_locale = match &ctx {
            MigContext::Course(c) => canvas_db::api_find::course_locale(pool, c.id).await?,
            _ => None,
        };
        let locale_ctx = match &ctx {
            MigContext::Course(c) => api::locale::Context::Course(course_locale.as_deref(), c.account_id),
            MigContext::Account(a) => api::locale::Context::Account(a.id),
            _ => api::locale::Context::None,
        };
        let lang = api::locale::infer(&call.ctx, locale_ctx).await?;
        let tools = migration_selection_tool_rows(&call.ctx, ct, ctx.id(), course, &chain, root, &lang).await?;
        let mut list = list;
        list.extend(tools.iter().map(|t| {
            let s = canvas_policy::facts::Settings::parse(t.settings.as_deref());
            json!({
                "type": format!("context_external_tool_{}", t.id),
                "requires_file_upload": false,
                "name": crate::page::rce::label_for_lang(t, &s, "migration_selection", &lang),
                "required_settings": [],
            })
        }));
        return Ok(call.json(Value::Array(list)));
    }

    Ok(call.json(Value::Array(list)))
}

/// The `fetch_external_tools` rows, sorted as [`migration_selection_tools`]
/// lists them in `lang`'s collation. `course` is the course searched (the
/// context itself or a group's course) and `chain` the account chain above
/// it, leaf first (the account itself for an account).
pub(super) async fn migration_selection_tool_rows(
    ctx: &crate::ctx::Ctx,
    ct: &str,
    context_id: i64,
    course: Option<i64>,
    chain: &[i64],
    root_account_id: i64,
    lang: &str,
) -> Result<Vec<canvas_db::page_env_store::ExternalToolRow>, Fallback> {
    // `contexts_to_search` has nothing for a user
    if ct == "User" {
        return Ok(Vec::new());
    }
    let pool = ctx.app.db.default_pool();
    let collation = api::locale::collation(lang);
    let mut tools = db::migration_selection_tools(pool, ct, context_id, course, chain, collation).await?;
    if tools.iter().any(|t| t.lti_version != "1.1") && registrations_next(ctx, root_account_id).await? {
        // `filter_by_unavailable_context_controls` (a group's path is its context's)
        let paths = crate::routes::lti::context_control_paths(chain, course);
        let available = canvas_db::lti_rows::context_control_available_deployment_ids(pool, &paths).await?;
        tools.retain(|t| t.lti_version == "1.1" || available.contains(&t.id));
    }
    Ok(tools)
}

async fn registrations_next(ctx: &crate::ctx::Ctx, root_account_id: i64) -> Result<bool, Fallback> {
    let env = canvas_flags::Env {
        pool: ctx.app.db.default_pool(),
        registry: &ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, root_account_id).await.map_err(api::raised::db_err)?;
    env.feature_enabled(&target, "lti_registrations_next").await.map_err(crate::routes::courses::flag_error)
}

// ---------------------------------------------------------------------------
// Actions: create & update
// ---------------------------------------------------------------------------

async fn create_action(call: Call, kind: &str, ctx_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let me = Some(UserId(me_id));
    let mut scope = GroupScope {
        users: vec![UserId(me_id)],
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants(p, me, "manage_course_content_add"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let Some(mtype) = call.params.get("migration_type") else {
        return Ok(bad_request_msg(&call, "Invalid migration_type"));
    };
    let Some(plugin) = find_migration_plugin(mtype) else {
        return Ok(bad_request_msg(&call, "Invalid migration_type"));
    };
    if !plugin.valid_contexts.contains(&ctx.context_type()) {
        return Ok(bad_request_msg(&call, "Unsupported migration_type for context"));
    }

    let pre_att_map = match call.params.value("pre_attachment") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let settings_map = match call.params.value("settings") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let pre_att_name = pre_att_map
        .and_then(|h| h.get("name"))
        .and_then(param_as_str)
        .filter(|s| !s.is_empty());
    let file_url = settings_map
        .and_then(|h| h.get("file_url"))
        .and_then(param_as_str)
        .filter(|s| !s.is_empty());
    let content_export_id_raw = settings_map
        .and_then(|h| h.get("content_export_id"))
        .and_then(param_as_str)
        .filter(|s| !s.is_empty());

    if plugin.requires_file_upload
        && pre_att_name.is_none()
        && file_url.is_none()
        && content_export_id_raw.is_none()
    {
        return Ok(bad_request_msg(
            &call,
            "File upload, file_url, or content_export_id is required",
        ));
    }

    // `lookup_sis_source_course`
    let mut resolved_source_course: Option<MigrationCourseRow> = None;
    if let Some(raw_src) = settings_map
        .and_then(|h| h.get("source_course_id"))
        .and_then(param_as_str)
    {
        let Some(sc) = resolve_course(&call, &raw_src).await? else {
            return Ok(not_found(&call));
        };
        resolved_source_course = Some(sc);
    }

    // Plugin required_options_validator
    let pool = call.ctx.app.db.default_pool();
    if plugin.id == "course_copy_importer" {
        let Some(ref src) = resolved_source_course else {
            return Ok(bad_request_msg(&call, "A course copy requires a source course."));
        };
        let src_scope = GroupScope {
            users: vec![UserId(me_id)],
            courses: vec![CourseId(src.id)],
            accounts: vec![AccountId(src.account_id), AccountId(src.root_account_id)],
            ..Default::default()
        };
        let mut src_perm = Perm::load(&call, &src_scope).await?;
        let can_copy = src_perm
            .ask(|p| {
                p.facts
                    .courses
                    .get(&CourseId(src.id))
                    .is_some_and(|c| p.grants(c, me, "read_as_admin") && p.grants(c, me, "read"))
            })
            .await?;
        if !can_copy {
            return Ok(bad_request_msg(
                &call,
                "You are not allowed to copy the source course.",
            ));
        }
    } else if plugin.id == "zip_file_importer" {
        let fid_raw = settings_map
            .and_then(|h| h.get("folder_id"))
            .and_then(param_as_str);
        // `!options[:folder_id]`: a blank id is present, and then not found
        let Some(fid_s) = fid_raw else {
            return Ok(bad_request_msg(&call, "A .zip upload requires a folder to upload to."));
        };
        // `course.folders.where(id: options[:folder_id])`
        let fid = crate::api::find::where_id(&fid_s).unwrap_or(crate::api::find::NO_ROW);
        if !db::folder_exists_in_context(pool, ctx.context_type(), ctx.id(), fid).await? {
            return Ok(bad_request_msg(
                &call,
                "The specified folder couldn't be found in this course.",
            ));
        }
    }

    let now = call.ctx.clock.now_naive();
    let root_account_id = ctx.root_account_id();
    if root_account_id == 0 {
        db::ensure_dummy_root_account(pool, now).await?;
    }

    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Session));
    let initiated_source = if in_app { "api_in_app" } else { "api" };
    let initial_ms = encode_hwia(vec![(
        RubyValue::Str("initiated_source".into()),
        RubyValue::Symbol(initiated_source.into()),
    )]);

    let mut cm = db::insert_content_migration(
        pool,
        &NewContentMigration {
            context_type: ctx.context_type(),
            context_id: ctx.id(),
            user_id: Some(me_id),
            workflow_state: "created",
            migration_type: mtype,
            migration_settings: Some(&initial_ms),
            source_course_id: resolved_source_course.as_ref().map(|c| c.id),
            root_account_id,
            started_at: None,
            finished_at: None,
            now,
        },
    )
    .await?;

    finish_update_migration(&call, &mut perm, &ctx, &mut cm, plugin, resolved_source_course, true).await.map_err(Fallback::after_write)
}

async fn update_action(call: Call, kind: &str, ctx_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants(p, me, "manage_course_content_edit"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut cm) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), id).await? else {
        return Ok(not_found(&call));
    };
    check_pre_processing_timeout(pool, &mut cm, call.ctx.clock.now_naive()).await?;
    // `find_migration_plugin(name)`: `name.include?` raises on nil, and an
    // unknown name leaves `@plugin` nil until `update_migration` reads
    // `@plugin.settings` (the timeout check may already have written)
    let nil_raise = |method: &str| {
        crate::after_write::page_exception(
            crate::after_write::RubyError { class: "NoMethodError", message: format!("undefined method '{method}' for nil") },
            Default::default(),
        )
    };
    let Some(mtype) = cm.migration_type.as_deref() else {
        return Err(nil_raise("include?"));
    };
    let plugin = find_migration_plugin(mtype);

    let mut resolved_source_course = None;
    if let Some(Param::Hash(h)) = call.params.value("settings") {
        if let Some(raw_src) = h.get("source_course_id").and_then(param_as_str) {
            let Some(sc) = resolve_course(&call, &raw_src).await? else {
                return Ok(not_found(&call));
            };
            resolved_source_course = Some(sc);
        }
    }
    let Some(plugin) = plugin else {
        return Err(nil_raise("settings"));
    };

    finish_update_migration(&call, &mut perm, &ctx, &mut cm, plugin, resolved_source_course, false).await
}

async fn finish_update_migration(
    call: &Call,
    perm: &mut Perm<'_>,
    ctx: &MigContext,
    cm: &mut ContentMigrationRow,
    plugin: super::MigrationPluginDef,
    resolved_source_course: Option<MigrationCourseRow>,
    is_create: bool,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut ms = yaml_hash_entries(cm.migration_settings.as_deref());

    // `update_migration_settings(params[:settings])`
    if let Some(Param::Hash(settings_map)) = call.params.value("settings") {
        for (k, v) in settings_map {
            if k == "source_course_id" {
                if let Some(ref sc) = resolved_source_course {
                    hash_set_str(&mut ms, "source_course_id", RubyValue::Int(sc.id));
                    continue;
                }
            }
            hash_set_str(&mut ms, k, param_to_ruby_value(v));
        }
    }

    // `set_date_shift_options` + `valid_date_shift_options`
    if let Some(Param::Hash(ds_map)) = call.params.value("date_shift_options") {
        let shift = param_to_boolean(ds_map.get("shift_dates"));
        let remove = param_to_boolean(ds_map.get("remove_dates"));
        if shift || remove {
            let allowed_keys = [
                "shift_dates",
                "remove_dates",
                "old_start_date",
                "old_end_date",
                "new_start_date",
                "new_end_date",
                "day_substitutions",
                "time_zone",
            ];
            let mut ds_entries = Vec::new();
            for (k, v) in ds_map {
                if allowed_keys.contains(&k.as_str()) {
                    ds_entries.push((RubyValue::Str(k.clone()), param_to_ruby_value(v)));
                }
            }
            hash_set_str(&mut ms, "date_shift_options", RubyValue::Hash(ds_entries));
        }
    }

    // Validate `date_shift_options`
    if let Some(RubyValue::Hash(ds_entries) | RubyValue::HashWithIndifferentAccess(ds_entries)) =
        hash_get(&ms, "date_shift_options")
    {
        let shift = ruby_truthy(hash_get(ds_entries, "shift_dates"));
        let remove = ruby_truthy(hash_get(ds_entries, "remove_dates"));
        let send_notifs = ruby_truthy(hash_get(&ms, "send_item_notifications"));
        let mut errs: Vec<&str> = Vec::new();
        if shift && remove {
            errs.push("cannot specify shift_dates and remove_dates simultaneously");
        }
        if send_notifs && (shift || remove) {
            errs.push("shift_dates or remove_dates cannot be combined with send_item_notifications");
        }
        if !errs.is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "date_shift_options": errs }),
            )));
        }
    }

    let selective_import = !plugin.no_selective_import
        && param_to_boolean(call.params.value("selective_import"));
    let mut do_not_run = call.params.has("do_not_run")
        && param_to_boolean(call.params.value("do_not_run"));

    // Determine `use_global_identifiers?`
    let global_ids = compute_use_global_identifiers(pool, cm, resolved_source_course.as_ref()).await?;

    if selective_import {
        hash_set_str(&mut ms, "import_immediately", RubyValue::Bool(false));
        if plugin.skip_conversion_step {
            cm.workflow_state = "exported".into();
            do_not_run = true;
        }
    } else if let (Some(Param::Hash(sel_map)), Some("course_copy_importer")) = (
        call.params.value("select"),
        call.params.get("migration_type").or(if is_create {
            cm.migration_type.as_deref()
        } else {
            None
        }),
    ) {
        let copy_opts = process_copy_params(sel_map, true, false, global_ids);
        let copy_val = RubyValue::HashWithIndifferentAccess(copy_opts);
        hash_set_str(
            &mut ms,
            "migration_ids_to_import",
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("copy".into()), copy_val.clone())]),
        );
        hash_set_str(&mut ms, "copy_options", copy_val);
    } else if let Some(Param::Hash(copy_map)) = call.params.value("copy") {
        let copy_opts = process_copy_params(copy_map, false, false, global_ids);
        let copy_val = RubyValue::HashWithIndifferentAccess(copy_opts);
        hash_set_str(
            &mut ms,
            "migration_ids_to_import",
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("copy".into()), copy_val.clone())]),
        );
        hash_set_str(&mut ms, "copy_options", copy_val);
        if call.params.value("import_immediately").is_some_and(|p| !matches!(p, Param::Null | Param::Bool(false))) {
            if let MigContext::Course(c) = ctx {
                if c.horizon_course {
                    hash_set_str(&mut ms, "import_immediately", RubyValue::Bool(true));
                }
            }
        }
    } else {
        hash_set_str(&mut ms, "import_immediately", RubyValue::Bool(true));
        let everything =
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]);
        hash_set_str(&mut ms, "copy_options", everything.clone());
        hash_set_str(
            &mut ms,
            "migration_ids_to_import",
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("copy".into()), everything)]),
        );
    }

    let ms_yaml = encode_hwia(ms);
    *cm = db::update_content_migration(
        pool,
        cm.id,
        &cm.workflow_state,
        Some(&ms_yaml),
        cm.started_at,
        cm.finished_at,
        cm.source_course_id,
        cm.attachment_id,
        cm.progress,
        now,
    )
    .await?;

    let mut preflight_json: Option<Value> = None;

    if let Some(Param::Hash(pre_att_map)) = call.params.value("pre_attachment") {
        cm.workflow_state = "pre_processing".into();
        if cm.started_at.is_none() {
            cm.started_at = Some(now);
        }
        // Check quota against `@content_migration.quota_context` (= `@context`)
        let store = LocalStore::from_env(call.ctx.app.test_mode)
            .map_err(crate::api::Fallback::after_write)?;
        let pre_map: Map<String, Value> = pre_att_map
            .iter()
            .map(|(k, v)| (k.clone(), param_to_json(v)))
            .collect();
        let pre_params = Params::default().with_json(pre_map);
        let quota_exceeded = if let Some(size_s) = pre_params.get("size") {
            let size = crate::api::paginate::ruby_to_i(size_s);
            let (quota, used) = canvas_db::files_store::get_quota(
                pool,
                ctx.context_type(),
                ctx.id(),
                Some(perm.site_admin),
            )
            .await?;
            quota < used.saturating_add(size)
        } else {
            false
        };

        if quota_exceeded {
            cm.workflow_state = "pre_process_error".into();
            preflight_json = Some(json!({ "message": "file size exceeds quota", "error": true }));
        } else {
            let opts = PreflightOpts {
                context_type: "ContentMigration",
                context_id: cm.id,
                root_account_id: cm.root_account_id.unwrap_or(ctx.root_account_id()),
                user_id: call.ctx.login.as_ref().map(|l| l.user.id),
                default_folder_id: None,
                check_quota: false, // already checked against context above
                temporary: false,
                file_param: None,
                usage_rights_required: false,
            };
            let outcome = file_store::preflight(call, &store, &opts, Some(&pre_params)).await.map_err(Fallback::after_write)?;
            let status = outcome.response.status();
            let body_bytes = axum::body::to_bytes(outcome.response.into_body(), 1 << 20)
                .await
                .unwrap_or_default();
            let mut val: Value =
                serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
            if !status.is_success() {
                cm.workflow_state = "pre_process_error".into();
                if let Some(m) = val.as_object_mut() {
                    m.insert("error".into(), json!(true));
                }
            } else if let Some(m) = val.as_object_mut() {
                // Quota was already checked against `ctx`; strip the internal
                // `quota_exemption` query param that `file_store::preflight`
                // appends when `check_quota: false` so `upload_url` matches Rails.
                if let Some(Value::String(u)) = m.get_mut("upload_url") {
                    if let Some((base, qs)) = u.split_once('?') {
                        let kept: Vec<&str> = qs
                            .split('&')
                            .filter(|p| !p.starts_with("quota_exemption="))
                            .collect();
                        *u = if kept.is_empty() {
                            base.to_string()
                        } else {
                            format!("{base}?{}", kept.join("&"))
                        };
                    }
                }
            }
            preflight_json = Some(val);
        }

        *cm = db::update_content_migration(
            pool,
            cm.id,
            &cm.workflow_state,
            cm.migration_settings.as_deref(),
            cm.started_at,
            cm.finished_at,
            cm.source_course_id,
            cm.attachment_id,
            cm.progress,
            now,
        )
        .await?;
        let skip_p = parse_yaml_doc(cm.migration_settings.as_deref())
            .is_some_and(|v| yval_truthy(v.get("skip_job_progress")));
        if !skip_p {
            db::reset_or_create_progress(
                pool,
                "ContentMigration",
                cm.id,
                "content_migration",
                cm.user_id,
                "queued",
                now,
            )
            .await?;
        }
    } else {
        // Check `settings[content_export_id]`
        let ce_id_opt = match call.params.value("settings") {
            Some(Param::Hash(h)) => h
                .get("content_export_id")
                .and_then(param_as_str)
                .filter(|s| !s.is_empty()),
            _ => None,
        };
        if let Some(ce_id_str) = ce_id_opt {
            let ce_id = crate::api::find::where_id(&ce_id_str).unwrap_or(crate::api::find::NO_ROW);
            let export = db::find_content_export_by_id(pool, ce_id).await?;
            let can_read = match &export {
                Some(e) => can_read_content_export(call, e).await?,
                None => false,
            };
            if let Some(e) = export.filter(|_| can_read) {
                if e.workflow_state == "exported" && e.attachment_id.is_some() {
                    let src_att_id = e.attachment_id.unwrap();
                    let mig_key = cc_create_key(&format!("attachment_{src_att_id}"), "", false);
                    let uuid = generate_uuid();
                    if let Some(cloned_id) = db::clone_attachment_for_migration(
                        pool,
                        src_att_id,
                        cm.id,
                        cm.root_account_id.unwrap_or(ctx.root_account_id()),
                        &mig_key,
                        &uuid,
                        now,
                    )
                    .await?
                    {
                        cm.attachment_id = Some(cloned_id);
                        *cm = db::update_content_migration(
                            pool,
                            cm.id,
                            &cm.workflow_state,
                            cm.migration_settings.as_deref(),
                            cm.started_at,
                            cm.finished_at,
                            cm.source_course_id,
                            cm.attachment_id,
                            cm.progress,
                            now,
                        )
                        .await?;
                    }
                } else {
                    *cm = db::update_content_migration(
                        pool,
                        cm.id,
                        "pre_process_error",
                        cm.migration_settings.as_deref(),
                        cm.started_at,
                        cm.finished_at,
                        cm.source_course_id,
                        cm.attachment_id,
                        cm.progress,
                        now,
                    )
                    .await?;
                    return Ok(bad_request_msg(call, "content export is incomplete"));
                }
            } else {
                *cm = db::update_content_migration(
                    pool,
                    cm.id,
                    "pre_process_error",
                    cm.migration_settings.as_deref(),
                    cm.started_at,
                    cm.finished_at,
                    cm.source_course_id,
                    cm.attachment_id,
                    cm.progress,
                    now,
                )
                .await?;
                return Ok(bad_request_msg(call, "invalid content export"));
            }
        }

        if !do_not_run {
            let root_acc = if let Some(raid) = cm.root_account_id.filter(|&id| id > 0) {
                db::account_by_id(pool, raid).await?
            } else {
                None
            };
            queue_content_migration(
                call,
                cm,
                plugin,
                root_acc.as_ref().and_then(|a| a.settings.as_deref()),
            )
            .await?;
        }
    }

    let mut list =
        serialize_content_migrations(call, perm, std::slice::from_ref(cm), preflight_json, &[])
            .await.map_err(Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap()))
}

pub(crate) async fn can_read_content_export(
    call: &Call,
    export: &db::ContentExportRow,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);

    // 1. User has content_share for this export
    if let Some(uid) = me_id {
        if db::user_has_content_share(pool, uid, export.id).await? {
            return Ok(true);
        }
    }

    let (Some(ct), Some(cid)) = (export.context_type.as_deref(), export.context_id) else {
        return Ok(false);
    };
    let Some(ctx) = load_context(call, ct, &cid.to_string()).await? else {
        return Ok(false);
    };

    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(call, &scope).await?;
    let et = export.export_type.as_deref().unwrap_or("");
    let is_zip_or_ud = matches!(et, "zip" | "user_data");
    let is_owner = export.user_id == me_id;

    perm.ask(|p| {
        if !is_zip_or_ud && ctx.grants_any(p, me, GRANULAR_FILE_PERMS) {
            return true;
        }
        if is_owner && ctx.grants(p, me, "read_as_admin") {
            return true;
        }
        if is_owner && is_zip_or_ud && ctx.grants(p, me, "read") {
            return true;
        }
        false
    })
    .await
}

async fn compute_use_global_identifiers(
    pool: &canvas_db::PgPool,
    cm: &ContentMigrationRow,
    resolved_src: Option<&MigrationCourseRow>,
) -> Result<bool, canvas_db::Error> {
    if let Some(ce) =
        db::find_content_export_for_migration(pool, cm.id, cm.source_course_id, cm.attachment_id)
            .await?
    {
        return Ok(ce.global_identifiers);
    }
    let src_id = resolved_src.map(|c| c.id).or(cm.source_course_id);
    if let Some(sid) = src_id {
        return Ok(!db::has_local_identifier_cc_export(pool, "Course", sid).await?);
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Selective Content Formatter (`content_migrations#content_list` & `content_exports_api#content_list`)
// ---------------------------------------------------------------------------

const SELECTIVE_TYPES: &[(&str, &str)] = &[
    ("context_modules", "Modules"),
    ("assignments", "Assignments"),
    ("quizzes", "Quizzes"),
    ("assessment_question_banks", "Question Banks"),
    ("discussion_topics", "Discussion Topics"),
    ("wiki_pages", "Pages"),
    ("context_external_tools", "External Tools"),
    ("tool_profiles", "Tool Profiles"),
    ("announcements", "Announcements"),
    ("calendar_events", "Calendar Events"),
    ("rubrics", "Rubrics"),
    ("groups", "Student Groups"),
    ("learning_outcomes", "Learning Outcomes"),
    ("attachments", "Files"),
];

pub(crate) fn is_valid_selective_type(t: Option<&str>) -> bool {
    match t {
        None => true,
        Some(s) => {
            SELECTIVE_TYPES.iter().any(|(k, _)| *k == s)
                || s.starts_with("submodules_")
                || s.starts_with("learning_outcome_groups_")
        }
    }
}

pub(crate) async fn format_course_selective_content(
    call: &Call,
    source_course_id: i64,
    base_url: &str,
    for_migration: bool,
    global_identifiers: bool,
    item_type: Option<&str>,
    include_blueprint_settings: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let prefix = if for_migration { "copy" } else { "select" };

    let make_item = |kind: &str, asset_prefix: &str, id: i64, title: String| -> Map<String, Value> {
        let mut obj = Map::new();
        obj.insert("type".into(), json!(kind));
        obj.insert("title".into(), json!(title));
        let asset_str = format!("{asset_prefix}_{id}");
        if for_migration {
            let mig_id = cc_create_key(&asset_str, "", global_identifiers);
            obj.insert("migration_id".into(), json!(mig_id));
            obj.insert("property".into(), json!(format!("{prefix}[{kind}][id_{mig_id}]")));
        } else {
            obj.insert("id".into(), json!(asset_str));
        }
        obj
    };

    let mut out: Vec<Value> = Vec::new();
    match item_type {
        None => {
            out.push(json!({
                "type": "course_settings",
                "property": format!("{prefix}[all_course_settings]"),
                "title": "Course Settings"
            }));
            out.push(json!({
                "type": "syllabus_body",
                "property": format!("{prefix}[all_syllabus_body]"),
                "title": "Syllabus Body"
            }));
            let counts = db::course_selective_counts(pool, source_course_id).await?;
            if counts.has_course_paces {
                out.push(json!({
                    "type": "course_paces",
                    "property": format!("{prefix}[all_course_paces]"),
                    "title": "Course Pace"
                }));
            }
            if include_blueprint_settings {
                out.push(json!({
                    "type": "blueprint_settings",
                    "property": format!("{prefix}[all_blueprint_settings]"),
                    "title": "Blueprint Settings"
                }));
            }
            let type_counts = [
                ("context_modules", "Modules", counts.context_modules),
                ("assignments", "Assignments", counts.assignments),
                ("quizzes", "Quizzes", counts.quizzes),
                ("assessment_question_banks", "Question Banks", counts.assessment_question_banks),
                ("discussion_topics", "Discussion Topics", counts.discussion_topics),
                ("wiki_pages", "Pages", counts.wiki_pages),
                ("context_external_tools", "External Tools", counts.context_external_tools),
                ("tool_profiles", "Tool Profiles", counts.tool_profiles),
                ("announcements", "Announcements", counts.announcements),
                ("calendar_events", "Calendar Events", counts.calendar_events),
                ("rubrics", "Rubrics", counts.rubrics),
                ("learning_outcomes", "Learning Outcomes", counts.learning_outcomes),
                ("attachments", "Files", counts.attachments),
            ];
            for (k, title, count) in type_counts {
                if count == 0 {
                    continue;
                }
                out.push(json!({
                    "type": k,
                    "property": format!("{prefix}[all_{k}]"),
                    "title": title,
                    "count": count,
                    "sub_items_url": format!("{base_url}?type={k}"),
                }));
            }
        }
        Some("assignments") => {
            let (groups, assignments) = db::selective_assignment_groups(pool, source_course_id).await?;
            for g in groups {
                let mut gobj = make_item(
                    "assignment_groups",
                    "assignment_group",
                    g.id,
                    g.name.unwrap_or_default(),
                );
                let mut subs = Vec::new();
                for a in assignments.iter().filter(|a| a.assignment_group_id == Some(g.id)) {
                    let mut aobj =
                        make_item("assignments", "assignment", a.id, a.title.clone().unwrap_or_default());
                    if let Some((lr_kind, lr_pref, lr_id, lr_title)) =
                        db::find_linked_submittable_for_assignment(pool, a.id).await?
                    {
                        let mut lr = make_item(lr_kind, lr_pref, lr_id, lr_title.clone());
                        lr.remove("title");
                        let msg = match lr_kind {
                            "quizzes" => format!("linked with Quiz '{lr_title}'"),
                            "discussion_topics" => format!("linked with Discussion Topic '{lr_title}'"),
                            _ => format!("linked with Wiki Page '{lr_title}'"),
                        };
                        lr.insert("message".into(), json!(msg));
                        aobj.insert("linked_resource".into(), Value::Object(lr));
                    }
                    subs.push(Value::Object(aobj));
                }
                if !subs.is_empty() {
                    gobj.insert("sub_items".into(), Value::Array(subs));
                }
                out.push(Value::Object(gobj));
            }
        }
        Some("attachments") => {
            let (folders, attachments) =
                db::selective_folders_and_attachments(pool, source_course_id).await?;
            for f in folders {
                let mut subs = Vec::new();
                for att in attachments.iter().filter(|a| a.folder_id == Some(f.id)) {
                    let title = att
                        .display_name
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or_else(|| att.filename.clone())
                        .unwrap_or_default();
                    subs.push(Value::Object(make_item("attachments", "attachment", att.id, title)));
                }
                if subs.is_empty() {
                    continue;
                }
                let ftitle = f
                    .full_name
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or(f.name)
                    .unwrap_or_default();
                let mut fobj = make_item("folders", "folder", f.id, ftitle);
                fobj.insert("sub_items".into(), Value::Array(subs));
                out.push(Value::Object(fobj));
            }
        }
        Some("learning_outcomes") => {
            if let Some(root_id) = db::root_outcome_group_id(pool, source_course_id).await? {
                let (groups, outcomes) = db::outcome_group_children(pool, root_id).await?;
                for (gid, title) in groups {
                    let mut obj = make_item("learning_outcome_groups", "learning_outcome_group", gid, title);
                    obj.insert(
                        "sub_items_url".into(),
                        json!(format!("{base_url}?type=learning_outcome_groups_{gid}")),
                    );
                    out.push(Value::Object(obj));
                }
                for (oid, title) in outcomes {
                    out.push(Value::Object(make_item("learning_outcomes", "learning_outcome", oid, title)));
                }
            }
        }
        Some(t) if t.starts_with("learning_outcome_groups_") => {
            let Some(gid) = t
                .strip_prefix("learning_outcome_groups_")
                .and_then(|s| s.parse::<i64>().ok())
            else {
                return Err(Fallback::NOT_FOUND);
            };
            let (groups, outcomes) = db::outcome_group_children(pool, gid).await?;
            for (cgid, title) in groups {
                let mut obj = make_item("learning_outcome_groups", "learning_outcome_group", cgid, title);
                obj.insert(
                    "sub_items_url".into(),
                    json!(format!("{base_url}?type=learning_outcome_groups_{cgid}")),
                );
                out.push(Value::Object(obj));
            }
            for (oid, title) in outcomes {
                out.push(Value::Object(make_item("learning_outcomes", "learning_outcome", oid, title)));
            }
        }
        Some(t) => {
            let asset_prefix = match t {
                "context_modules" => "context_module",
                "quizzes" => "quizzes:quiz",
                "assessment_question_banks" => "assessment_question_bank",
                "discussion_topics" => "discussion_topic",
                "announcements" => "discussion_topic",
                "wiki_pages" => "wiki_page",
                "context_external_tools" => "context_external_tool",
                "tool_profiles" => "lti:tool_proxy",
                "calendar_events" => "calendar_event",
                "rubrics" => "rubric",
                "groups" => "group",
                _ => return Ok(Value::Array(out)),
            };
            let rows = db::selective_simple_items(pool, source_course_id, t).await?;
            for row in rows {
                let mut obj = make_item(t, asset_prefix, row.id, row.title.unwrap_or_default());
                if matches!(t, "quizzes" | "discussion_topics" | "wiki_pages") {
                    if let Some(aid) = row.assignment_id {
                        if let Some((a_id, a_title)) = db::find_assignment_title(pool, aid).await? {
                            let mut lr = make_item("assignments", "assignment", a_id, a_title.clone());
                            lr.remove("title");
                            lr.insert(
                                "message".into(),
                                json!(format!("linked with Assignment '{a_title}'")),
                            );
                            obj.insert("linked_resource".into(), Value::Object(lr));
                        }
                    }
                }
                out.push(Value::Object(obj));
            }
        }
    }
    Ok(Value::Array(out))
}

async fn selective_data_action(
    call: Call,
    kind: &str,
    ctx_raw: String,
    id_raw: String,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), id).await? else {
        return Ok(not_found(&call));
    };

    let item_type = call.params.get("type").filter(|s| !s.is_empty());
    if !is_valid_selective_type(item_type) {
        return Ok(bad_request_msg(&call, "unsupported migration type"));
    }

    let base_url = format!(
        "{}/api/v1/courses/{}/content_migrations/{}/selective_data",
        call.origin,
        ctx.id(),
        cm.id
    );

    if cm.migration_type.as_deref() != Some("course_copy_importer") {
        let data = format_overview_selective_content(&call, &ctx, &cm, &base_url, item_type).await?;
        return Ok(call.json(data));
    }

    let ms = parse_yaml_doc(cm.migration_settings.as_deref());
    let src_id = cm.source_course_id.or_else(|| {
        ms.as_ref().and_then(|v| {
            v.get("source_course_id").and_then(|sv| match sv {
                YVal::Int(n) => Some(*n),
                YVal::Str(s) => s.parse().ok(),
                _ => None,
            })
        })
    });
    let Some(source_course_id) = src_id else {
        return Ok(call.json(json!([])));
    };

    let global_ids = compute_use_global_identifiers(pool, &cm, None).await?;
    let include_bp = if let MigContext::Course(ref c) = ctx {
        let src_is_master = db::is_master_course(pool, source_course_id).await?;
        let dst_elig = db::blueprint_eligible(pool, c.id).await?;
        if src_is_master && dst_elig {
            let cm_user = cm.user_id.map(UserId);
            let bp_scope = GroupScope {
                users: cm_user.into_iter().collect(),
                accounts: vec![AccountId(c.account_id), AccountId(c.root_account_id)],
                ..Default::default()
            };
            let mut bp_perm = Perm::load(&call, &bp_scope).await?;
            bp_perm
                .ask(|p| {
                    let a = p.account(AccountId(c.account_id));
                    p.grants(a, cm_user, "manage_courses_admin")
                        && p.grants(a, cm_user, "manage_master_courses")
                })
                .await?
        } else {
            false
        }
    } else {
        false
    };

    let data = format_course_selective_content(
        &call,
        source_course_id,
        &base_url,
        true,
        global_ids,
        item_type,
        include_bp,
    )
    .await?;
    Ok(call.json(data))
}

fn json_truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// An overview attachment's `path_name` as a `group_by` key.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FolderKey {
    Nil,
    False,
    Str(String),
}

impl FolderKey {
    /// `rb_cmperr`: the receiver's class, the argument inspected when it's a special constant.
    fn names(&self) -> (&'static str, &'static str) {
        match self {
            FolderKey::Nil => ("NilClass", "nil"),
            FolderKey::False => ("FalseClass", "false"),
            FolderKey::Str(_) => ("String", "String"),
        }
    }

    fn cmp(&self, other: &FolderKey) -> Result<std::cmp::Ordering, String> {
        match (self, other) {
            (FolderKey::Str(a), FolderKey::Str(b)) => Ok(a.as_bytes().cmp(b.as_bytes())),
            (FolderKey::Nil, FolderKey::Nil) | (FolderKey::False, FolderKey::False) => Ok(std::cmp::Ordering::Equal),
            (a, b) => Err(format!("comparison of {} with {} failed", a.names().0, b.names().1)),
        }
    }
}

/// `Array#sort_by` through glibc's `qsort_r` (a top-down merge sort, left half
/// `n / 2`): sorts `groups` by key, or names the first unlike comparison.
fn ruby_msort<T: Clone>(groups: &mut [(FolderKey, T)]) -> Result<(), String> {
    let n = groups.len();
    if n <= 1 {
        return Ok(());
    }
    let n1 = n / 2;
    ruby_msort(&mut groups[..n1])?;
    ruby_msort(&mut groups[n1..])?;
    let (left, right) = (groups[..n1].to_vec(), groups[n1..].to_vec());
    let (mut i, mut j, mut k) = (0, 0, 0);
    while i < left.len() && j < right.len() {
        if left[i].0.cmp(&right[j].0)? != std::cmp::Ordering::Greater {
            groups[k] = left[i].clone();
            i += 1;
        } else {
            groups[k] = right[j].clone();
            j += 1;
        }
        k += 1;
    }
    for x in left[i..].iter().chain(&right[j..]) {
        groups[k] = x.clone();
        k += 1;
    }
    Ok(())
}

/// A JSON value's Ruby class after `JSON.parse`.
fn ruby_json_class(v: &Value) -> &'static str {
    match v {
        Value::Null => "NilClass",
        Value::Bool(true) => "TrueClass",
        Value::Bool(false) => "FalseClass",
        Value::Number(n) if n.is_f64() => "Float",
        Value::Number(_) => "Integer",
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

/// `get_content_from_overview` on an overview file whose JSON isn't a hash:
/// the first `course_data[...]` call raises, except on a String, where `[]`
/// finds substrings and `[]=` raises once a key isn't one.
fn non_hash_overview(v: &Value, raw: &[u8], item_type: Option<&str>) -> Result<Value, Fallback> {
    let no_method = |m: &str, recv: &str| Fallback::raised("NoMethodError", format!("undefined method '{m}' for {recv}"));
    let into_integer = || Fallback::raised("TypeError", "no implicit conversion of String into Integer".into());
    let s = match v {
        Value::Null => return Err(no_method("[]", "nil")),
        Value::Bool(b) => return Err(no_method("[]", if *b { "true" } else { "false" })),
        Value::Array(_) => return Err(into_integer()),
        Value::Number(_) => {
            let float = raw.iter().any(|b| matches!(b, b'.' | b'e' | b'E'));
            return Err(if float { no_method("[]", "an instance of Float") } else { into_integer() });
        }
        Value::String(s) => s.as_str(),
        Value::Object(_) => unreachable!("a hash overview"),
    };
    let string = "an instance of String";
    let arity = |expected: &str| Fallback::raised("ArgumentError", format!("wrong number of arguments (given 0, expected {expected})"));
    // `separate_announcements`: `"discussion_topics".partition { ... }`
    if s.contains("discussion_topics") {
        return Err(arity("1"));
    }
    // `data["attachments"] ||= data["file_map"]&.values`, then the other aliases
    if !s.contains("attachments") {
        if s.contains("file_map") {
            return Err(no_method("values", string));
        }
        return Err(Fallback::raised("IndexError", "string not matched".into()));
    }
    for dst in ["quizzes", "context_modules", "wiki_pages", "context_external_tools", "learning_outcomes"] {
        if !s.contains(dst) {
            return Err(Fallback::raised("IndexError", "string not matched".into()));
        }
    }
    if s.contains("assessment_question_banks") {
        return Err(no_method("reject!", string));
    }
    Err(match item_type {
        // `course_data[type2].count` on the first present type ("context_modules" is)
        None => arity("1+"),
        Some(t) if t.starts_with("submodules_") => no_method("detect", string),
        Some("assignments") if s.contains("assignments") && !s.contains("assignment_groups") => {
            no_method("select", string)
        }
        Some(t) if s.contains(t) => no_method("each", string),
        // `elsif course_data[type]` is nil: an empty `content_list`
        Some(_) => return Ok(Value::Array(Vec::new())),
    })
}

/// `SelectiveContentFormatter#get_content_from_overview`: reads the overview
/// attachment JSON from local storage and formats top-level or typed selective
/// content lists identically to Rails.
async fn format_overview_selective_content(
    call: &Call,
    ctx: &MigContext,
    cm: &ContentMigrationRow,
    base_url: &str,
    item_type: Option<&str>,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `get_content_list`: no `overview_attachment` raises
    let att = match cm.overview_attachment_id {
        Some(att_id) => canvas_db::files_store::attachment_by_id(pool, att_id).await?,
        None => None,
    };
    let Some(att) = att else {
        return Err(Fallback::raised("RuntimeError", "course hasn't been converted".into()));
    };
    // `overview_attachment.open`: `File.open(full_filename, "rb")`
    let Some((path_id, filename)) = crate::file_store::resolve_storage_location(pool, &att).await? else {
        return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into()));
    };
    let store = crate::file_store::LocalStore::from_env(call.ctx.app.test_mode)?;
    let bytes = store.read(path_id, &filename).map_err(|_| {
        let path = store.rails_full_filename(path_id, &filename);
        Fallback::raised("Errno::ENOENT", format!("No such file or directory @ rb_sysopen - {}", path))
    })?;
    let mut data: Map<String, Value> = match crate::api::json::ruby_parse(&bytes) {
        Ok(Value::Object(m)) => m,
        Ok(other) => return non_hash_overview(&other, &bytes, item_type),
        Err(e) => return Err(Fallback::raised(e.class, e.message)),
    };

    // `separate_announcements`
    if let Some(Value::Array(topics)) = data.remove("discussion_topics") {
        let mut anns = Vec::new();
        let mut rest = Vec::new();
        for t in topics {
            if t.get("type").and_then(Value::as_str) == Some("announcement") {
                anns.push(t);
            } else {
                rest.push(t);
            }
        }
        if !anns.is_empty() {
            let entry = data
                .entry("announcements".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(existing) = entry {
                existing.extend(anns);
            }
        }
        data.insert("discussion_topics".into(), Value::Array(rest));
    }

    // Aliases (`||=`)
    if !json_truthy(data.get("attachments")) {
        if let Some(Value::Object(fm)) = data.get("file_map") {
            let vals: Vec<Value> = fm.values().cloned().collect();
            data.insert("attachments".into(), Value::Array(vals));
        }
    }
    for (dst, src) in [
        ("quizzes", "assessments"),
        ("context_modules", "modules"),
        ("wiki_pages", "wikis"),
        ("context_external_tools", "external_tools"),
        ("learning_outcomes", "outcomes"),
    ] {
        if !json_truthy(data.get(dst)) {
            if let Some(v) = data.get(src).cloned() {
                if json_truthy(Some(&v)) {
                    data.insert(dst.into(), v);
                }
            }
        }
    }

    // Reject auto-generated quiz question banks for canvas imports
    if matches!(
        cm.migration_type.as_deref(),
        Some("course_copy_importer" | "canvas_cartridge_importer")
    ) {
        if let Some(Value::Array(banks)) = data.get_mut("assessment_question_banks") {
            banks.retain(|item| !json_truthy(item.get("for_quiz")));
        }
    }

    let mut out: Vec<Value> = Vec::new();
    match item_type {
        None => {
            if let Some(course) = data.get("course").filter(|v| json_truthy(Some(v))) {
                out.push(json!({
                    "type": "course_settings",
                    "property": "copy[all_course_settings]",
                    "title": "Course Settings"
                }));
                if json_truthy(course.get("syllabus_body")) {
                    out.push(json!({
                        "type": "syllabus_body",
                        "property": "copy[all_syllabus_body]",
                        "title": "Syllabus Body"
                    }));
                }
            }
            if json_truthy(data.get("course_paces")) {
                out.push(json!({
                    "type": "course_paces",
                    "property": "copy[all_course_paces]",
                    "title": "Course Pace"
                }));
            }
            for &(type2, title) in SELECTIVE_TYPES {
                if let Some(Value::Array(arr)) = data.get(type2) {
                    if !arr.is_empty() {
                        out.push(json!({
                            "type": type2,
                            "property": format!("copy[all_{type2}]"),
                            "title": title,
                            "count": arr.len(),
                            "sub_items_url": format!("{base_url}?type={type2}"),
                        }));
                    }
                }
            }
        }
        Some(t) if t.starts_with("submodules_") => {
            let parent_mig_id = &t["submodules_".len()..];
            // `submodule_data(course_data["context_modules"], ...)` calls `detect` on it
            match data.get("context_modules").unwrap_or(&Value::Null) {
                Value::Array(mods) => {
                    if let Some(subs) = find_submodules(mods, parent_mig_id) {
                        for item in subs {
                            out.push(Value::Object(overview_item_hash("context_modules", item, base_url)?));
                        }
                    }
                }
                // a Hash yields `[key, value]` pairs, and `pair["migration_id"]` raises
                Value::Object(m) if m.is_empty() => {}
                Value::Object(_) => {
                    return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()));
                }
                other => {
                    let recv = match other {
                        Value::Null => "nil".to_string(),
                        Value::Bool(b) => b.to_string(),
                        v => format!("an instance of {}", ruby_json_class(v)),
                    };
                    return Err(Fallback::raised("NoMethodError", format!("undefined method 'detect' for {recv}")));
                }
            }
        }
        Some(t) => {
            if let Some(Value::Array(items)) = data.get(t) {
                match t {
                    "assignments" => {
                        let mut added: Vec<String> = Vec::new();
                        if let Some(Value::Array(groups)) = data.get("assignment_groups") {
                            for g in groups {
                                let mut gobj = overview_item_hash("assignment_groups", g, base_url)?;
                                let g_mig = g.get("migration_id").and_then(Value::as_str);
                                let mut sub_items = Vec::new();
                                for a in items {
                                    if a.get("assignment_group_migration_id").and_then(Value::as_str) == g_mig {
                                        sub_items.push(Value::Object(overview_item_hash("assignments", a, base_url)?));
                                        if let Some(amid) = a.get("migration_id").and_then(Value::as_str) {
                                            added.push(amid.to_string());
                                        }
                                    }
                                }
                                if !sub_items.is_empty() {
                                    gobj.insert("sub_items".into(), Value::Array(sub_items));
                                }
                                out.push(Value::Object(gobj));
                            }
                        }
                        for a in items {
                            let amid = a.get("migration_id").and_then(Value::as_str);
                            if amid.is_some_and(|m| added.iter().any(|x| x == m)) {
                                continue;
                            }
                            out.push(Value::Object(overview_item_hash("assignments", a, base_url)?));
                        }
                    }
                    "attachments" => {
                        // `group_by { |a| a["path_name"] }` after stripping the file name
                        let mut groups: Vec<(FolderKey, Vec<Value>)> = Vec::new();
                        for a in items {
                            let mut a_clone = a.clone();
                            let key = match a.get("path_name") {
                                None | Some(Value::Null) => FolderKey::Nil,
                                Some(Value::Bool(false)) => FolderKey::False,
                                Some(Value::String(pn)) => {
                                    // `gsub!(%r{/[^/]*\z}, "")`
                                    let stripped = pn.rfind('/').map_or(pn.as_str(), |idx| &pn[..idx]).to_string();
                                    if let Value::Object(ref mut m) = a_clone {
                                        m.insert("path_name".into(), Value::String(stripped.clone()));
                                    }
                                    FolderKey::Str(stripped)
                                }
                                Some(other) => {
                                    let recv = match other {
                                        Value::Bool(_) => "true".to_string(),
                                        v => format!("an instance of {}", ruby_json_class(v)),
                                    };
                                    return Err(Fallback::raised(
                                        "NoMethodError",
                                        format!("undefined method 'gsub!' for {recv}"),
                                    ));
                                }
                            };
                            match groups.iter_mut().find(|(k, _)| *k == key) {
                                Some((_, list)) => list.push(a_clone),
                                None => groups.push((key, vec![a_clone])),
                            }
                        }
                        // `sort_by(&:first)`: glibc's merge sort, raising on the first
                        // comparison of unlike keys
                        ruby_msort(&mut groups).map_err(|m| Fallback::raised("ArgumentError", m))?;
                        for (key, atts) in groups {
                            let folder_name = match key {
                                FolderKey::Str(s) => s,
                                k => {
                                    if atts.len() == 1 && matches!(atts[0].get("file_name"), None | Some(Value::Null)) && k == FolderKey::Nil {
                                        out.push(Value::Object(overview_item_hash("attachments", &atts[0], base_url)?));
                                        continue;
                                    }
                                    if atts.len() == 1 && atts[0].get("file_name") == Some(&Value::Bool(false)) && k == FolderKey::False {
                                        out.push(Value::Object(overview_item_hash("attachments", &atts[0], base_url)?));
                                        continue;
                                    }
                                    let what = if k == FolderKey::Nil { "nil" } else { "false" };
                                    return Err(Fallback::raised(
                                        "TypeError",
                                        format!("no implicit conversion of {what} into String"),
                                    ));
                                }
                            };
                            if atts.len() == 1
                                && atts[0].get("file_name").and_then(Value::as_str) == Some(folder_name.as_str())
                            {
                                out.push(Value::Object(overview_item_hash("attachments", &atts[0], base_url)?));
                            } else {
                                let mig_id = super::md5_hex(folder_name.as_bytes());
                                let mut sub_items = Vec::with_capacity(atts.len());
                                for att in &atts {
                                    sub_items.push(Value::Object(overview_item_hash("attachments", att, base_url)?));
                                }
                                out.push(json!({
                                    "type": "folders",
                                    "property": format!("copy[folders][id_{mig_id}]"),
                                    "title": folder_name,
                                    "migration_id": mig_id,
                                    "sub_items": sub_items,
                                }));
                            }
                        }
                    }
                    "learning_outcomes"
                        if matches!(ctx, MigContext::Course(_) | MigContext::Group(_))
                            && data.get("learning_outcome_groups").and_then(Value::as_array).is_some() =>
                    {
                        let groups = data.get("learning_outcome_groups").and_then(Value::as_array).unwrap();
                        for g in groups {
                            out.push(Value::Object(overview_outcome_group(g, items, base_url)?));
                        }
                        for outcome in items {
                            if outcome.get("parent_migration_id").is_none_or(Value::is_null) {
                                out.push(Value::Object(overview_item_hash("learning_outcomes", outcome, base_url)?));
                            }
                        }
                    }
                    "assessment_question_banks" => {
                        let ms = parse_yaml_doc(cm.migration_settings.as_deref());
                        let qbank_id = ms.as_ref().and_then(|v| {
                            v.get("question_bank_id").and_then(|sv| match sv {
                                YVal::Int(n) => Some(*n),
                                YVal::Str(s) => s.parse().ok(),
                                _ => None,
                            })
                        });
                        let qbank_name = ms
                            .as_ref()
                            .and_then(|v| v.get("question_bank_name"))
                            .and_then(|sv| match sv {
                                YVal::Str(s) if !s.is_empty() => Some(s.clone()),
                                _ => None,
                            });
                        let global_ids = compute_use_global_identifiers(pool, cm, None).await?;
                        let supports_banks = matches!(ctx, MigContext::Course(_) | MigContext::Account(_));
                        for item in items {
                            let mut obj = overview_item_hash(t, item, base_url)?;
                            let blank = obj
                                .get("title")
                                .and_then(Value::as_str)
                                .is_none_or(|s| s.trim().is_empty());
                            if blank && supports_banks {
                                let mut resolved: Option<String> = None;
                                if let Some(mid) = obj.get("migration_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                    resolved = db::find_question_bank_title_by_migration_id(
                                        pool,
                                        ctx.context_type(),
                                        ctx.id(),
                                        mid,
                                    )
                                    .await?;
                                } else if let Some(bid) = qbank_id {
                                    resolved = db::find_question_bank_title_by_id(
                                        pool,
                                        ctx.context_type(),
                                        ctx.id(),
                                        bid,
                                    )
                                    .await?;
                                }
                                if let Some(t) = resolved {
                                    obj.insert("title".into(), Value::String(t));
                                }
                                // Ruby `hash[:title] ||= ...` only replaces nil (not "").
                                if obj.get("title").is_none_or(Value::is_null) {
                                    let fallback_title = qbank_name
                                        .clone()
                                        .unwrap_or_else(|| "Imported Questions".to_string());
                                    obj.insert("title".into(), Value::String(fallback_title));
                                }
                                let title_str = obj
                                    .get("title")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if obj.get("migration_id").is_none_or(Value::is_null) {
                                    let key = super::cc_create_key(title_str, "assessment_question_bank", global_ids);
                                    obj.insert("migration_id".into(), Value::String(key));
                                }
                            }
                            out.push(Value::Object(obj));
                        }
                    }
                    _ => {
                        for item in items {
                            out.push(Value::Object(overview_item_hash(t, item, base_url)?));
                        }
                    }
                }
            }
        }
    }
    Ok(Value::Array(out))
}

fn find_submodules<'a>(modules: &'a [Value], parent_mig_id: &str) -> Option<&'a [Value]> {
    for m in modules {
        if m.get("migration_id").and_then(Value::as_str) == Some(parent_mig_id) {
            return m.get("submodules").and_then(Value::as_array).map(Vec::as_slice);
        }
    }
    for m in modules {
        if let Some(subs) = m.get("submodules").and_then(Value::as_array) {
            if let Some(found) = find_submodules(subs, parent_mig_id) {
                return Some(found);
            }
        }
    }
    None
}

fn overview_outcome_group(
    group: &Value,
    outcomes: &[Value],
    base_url: &str,
) -> Result<Map<String, Value>, Fallback> {
    let mut item = overview_item_hash("learning_outcome_groups", group, base_url)?;
    let mut sub_items = Vec::new();
    if let Some(children) = group.get("child_groups").and_then(Value::as_array) {
        for sub in children {
            sub_items.push(Value::Object(overview_outcome_group(sub, outcomes, base_url)?));
        }
    }
    let g_mig = group.get("migration_id");
    for outcome in outcomes {
        if outcome.get("parent_migration_id") == g_mig && g_mig.is_some_and(|v| !v.is_null()) {
            sub_items.push(Value::Object(overview_item_hash("learning_outcomes", outcome, base_url)?));
        }
    }
    item.insert("sub_items".into(), Value::Array(sub_items));
    Ok(item)
}

fn overview_item_hash(
    kind: &str,
    item: &Value,
    base_url: &str,
) -> Result<Map<String, Value>, Fallback> {
    let mig_val = item.get("migration_id").cloned().unwrap_or(Value::Null);
    let mig_str = match &mig_val {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let mut obj = Map::new();
    obj.insert("type".into(), json!(kind));
    obj.insert("property".into(), json!(format!("copy[{kind}][id_{mig_str}]")));
    obj.insert("title".into(), item.get("title").cloned().unwrap_or(Value::Null));
    obj.insert("migration_id".into(), mig_val);

    match kind {
        "attachments" => {
            obj.insert("path".into(), item.get("path_name").cloned().unwrap_or(Value::Null));
            obj.insert("title".into(), item.get("file_name").cloned().unwrap_or(Value::Null));
        }
        "assessment_question_banks" => {}
        "context_modules" => {
            obj.insert("item_count".into(), item.get("item_count").cloned().unwrap_or(Value::Null));
            if let Some(Value::Array(subs)) = item.get("submodules") {
                obj.insert("submodule_count".into(), json!(subs.len()));
                let escaped: String = form_urlencoded::byte_serialize(mig_str.as_bytes()).collect();
                obj.insert(
                    "sub_items_url".into(),
                    json!(format!("{base_url}?type=submodules_{escaped}")),
                );
            }
        }
        _ => {}
    }

    if kind == "assignments" {
        if let Some(m) = item.get("quiz_migration_id").filter(|v| json_truthy(Some(v))) {
            obj.insert("linked_resource".into(), json!({ "type": "quizzes", "migration_id": m }));
        } else if let Some(m) = item.get("topic_migration_id").filter(|v| json_truthy(Some(v))) {
            obj.insert("linked_resource".into(), json!({ "type": "discussion_topics", "migration_id": m }));
        } else if let Some(m) = item.get("page_migration_id").filter(|v| json_truthy(Some(v))) {
            obj.insert("linked_resource".into(), json!({ "type": "wiki_pages", "migration_id": m }));
        }
    } else if matches!(kind, "discussion_topics" | "quizzes" | "wiki_pages") {
        if let Some(m) = item.get("assignment_migration_id").filter(|v| json_truthy(Some(v))) {
            obj.insert("linked_resource".into(), json!({ "type": "assignments", "migration_id": m }));
        }
    }

    Ok(obj)
}

// ---------------------------------------------------------------------------
// Action: asset_id_mapping
// ---------------------------------------------------------------------------

async fn asset_id_mapping_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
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
            p.facts.courses.get(&CourseId(course.id)).is_some_and(|c| {
                GRANULAR_MANAGE_COURSE_CONTENT
                    .iter()
                    .any(|r| p.grants(c, me, r))
            })
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = db::find_content_migration(pool, "Course", course.id, id).await? else {
        return Ok(not_found(&call));
    };
    if cm.workflow_state != "imported" {
        return Ok(bad_request_msg(&call, "Migration is incomplete"));
    }
    let Some(source_course_id) = cm.source_course_id else {
        return Ok(bad_request_msg(
            &call,
            "Migration is not course copy or blueprint",
        ));
    };

    let file_verifiers = perm
        .feature_enabled(
            ContextRef::Account(course.root_account_id),
            "file_verifiers_for_quiz_links",
        )
        .await?;

    let master_template_id = if cm.migration_type.as_deref() == Some("master_course_import") {
        if let Some(sub_id) = cm.child_subscription_id {
            db::find_child_subscription(pool, course.id, Some(sub_id))
                .await?
                .map(|s| s.master_template_id)
        } else {
            None
        }
    } else {
        None
    };

    let global_ids =
        master_template_id.is_some() || compute_use_global_identifiers(pool, &cm, None).await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;

    let mut mapping: Map<String, Value> = Map::new();
    let asset_types = [
        ("Assignment", "assignments", "assignment", false),
        ("Announcement", "announcements", "discussion_topic", true),
        ("Attachment", "files", "attachment", false),
        ("ContentTag", "module_items", "content_tag", false),
        ("ContextModule", "modules", "context_module", false),
        ("DiscussionTopic", "discussion_topics", "discussion_topic", true),
        ("Quizzes::Quiz", "quizzes", "quizzes:quiz", true),
        ("WikiPage", "pages", "wiki_page", true),
    ];

    for (asset_type, api_key, asset_prefix, has_attached_assignment) in asset_types {
        let dest_rows = db::asset_map_dest_rows(pool, course.id, asset_type).await?;
        if api_key == "files" && file_verifiers {
            let mut verifiers = Map::new();
            for row in &dest_rows {
                if let Some(ref u) = row.uuid {
                    verifiers.insert(row.id.to_string(), json!(u));
                }
            }
            if !verifiers.is_empty() {
                mapping.insert("verifiers".into(), Value::Object(verifiers));
            }
        }
        if dest_rows.is_empty() {
            continue;
        }

        let mut dest_by_mig: HashMap<String, &db::AssetMapRow> = HashMap::new();
        for row in &dest_rows {
            if let Some(ref mid) = row.migration_id {
                dest_by_mig.insert(mid.clone(), row);
            }
        }
        if dest_by_mig.is_empty() {
            continue;
        }

        let entry = mapping
            .entry(api_key.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        let key_map = entry.as_object_mut().unwrap();

        let make_fields = |row: &db::AssetMapRow, is_dest: bool| -> Map<String, Value> {
            let mut f = Map::new();
            f.insert("id".into(), json!(row.id.to_string()));
            if is_dest && has_attached_assignment {
                if let Some(aid) = row.assignment_id {
                    f.insert("shell_id".into(), json!(aid));
                }
            }
            if asset_type == "WikiPage" {
                f.insert("url".into(), json!(row.url));
                // WikiPage#current_lookup_id is `id` when no revision lookup
                f.insert("current_lookup_id".into(), json!(row.id));
            } else if asset_type == "Attachment" {
                f.insert("media_entry_id".into(), json!(row.media_entry_id));
                if file_verifiers {
                    f.insert("uuid".into(), json!(row.uuid));
                }
            }
            f
        };

        if let Some(tid) = master_template_id {
            if asset_type == "ContentTag" {
                let src_ids = db::source_context_module_tag_ids(pool, source_course_id).await?;
                let prefix = format!("mastercourse_{default_shard}_{tid}_");
                for src_id in src_ids {
                    let gs = format!("content_tag_{src_id}");
                    let mig_id = format!("{prefix}{}", super::md5_hex(gs.as_bytes()));
                    if let Some(drow) = dest_by_mig.get(&mig_id) {
                        key_map.insert(src_id.to_string(), json!(drow.id.to_string()));
                        key_map.insert(
                            mig_id,
                            json!({
                                "source": { "id": src_id.to_string() },
                                "destination": { "id": drow.id.to_string() },
                            }),
                        );
                    }
                }
            } else {
                let mig_keys: Vec<String> = dest_by_mig.keys().cloned().collect();
                let src_rows =
                    db::blueprint_source_rows_for_mig_ids(pool, tid, asset_type, &mig_keys).await?;
                let mut assignment_pairs: Vec<(String, i64, i64)> = Vec::new();
                for srow in &src_rows {
                    let Some(ref mig_id) = srow.migration_id else {
                        continue;
                    };
                    let Some(drow) = dest_by_mig.get(mig_id) else {
                        continue;
                    };
                    let mut sf = make_fields(srow, false);
                    sf.insert("content_id".into(), json!(srow.id));
                    sf.insert("migration_id".into(), json!(mig_id));
                    if has_attached_assignment {
                        sf.insert("assignment_id".into(), json!(srow.assignment_id));
                    }
                    let df = make_fields(drow, true);
                    key_map.insert(srow.id.to_string(), json!(drow.id.to_string()));
                    key_map.insert(
                        mig_id.clone(),
                        json!({ "source": Value::Object(sf), "destination": Value::Object(df) }),
                    );
                    if let (Some(dst_shell), Some(src_aid)) = (drow.assignment_id, srow.assignment_id)
                    {
                        assignment_pairs.push((mig_id.clone(), src_aid, dst_shell));
                    }
                }
                if !assignment_pairs.is_empty() {
                    let a_map = mapping
                        .entry("assignments".to_string())
                        .or_insert_with(|| Value::Object(Map::new()))
                        .as_object_mut()
                        .unwrap();
                    for (mig_id, src_aid, dst_shell) in assignment_pairs {
                        a_map.insert(src_aid.to_string(), json!(dst_shell.to_string()));
                        a_map.insert(
                            mig_id,
                            json!({
                                "source": { "id": src_aid.to_string() },
                                "destination": { "id": dst_shell.to_string() },
                            }),
                        );
                    }
                }
            }
        } else {
            let src_rows = db::asset_map_source_rows(pool, source_course_id, asset_type).await?;
            let mut src_by_mig: HashMap<String, &db::AssetMapRow> = HashMap::new();
            for srow in &src_rows {
                let asset_str = format!("{asset_prefix}_{}", srow.id);
                let mig_id = cc_create_key(&asset_str, "", global_ids);
                src_by_mig.insert(mig_id, srow);
            }
            for (mig_id, drow) in &dest_by_mig {
                let df = make_fields(drow, true);
                let sf = if let Some(srow) = src_by_mig.get(mig_id) {
                    key_map.insert(srow.id.to_string(), json!(drow.id.to_string()));
                    make_fields(srow, false)
                } else {
                    Map::new()
                };
                key_map.insert(
                    mig_id.clone(),
                    json!({ "source": Value::Object(sf), "destination": Value::Object(df) }),
                );
            }
        }
    }

    Ok(call.json(Value::Object(mapping)))
}
