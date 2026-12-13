//! `ContentImportsController`:
//! - `GET /api/v1/courses/:course_id/course_copy/:id` (`copy_course_status`)
//! - `POST /api/v1/courses/:course_id/course_copy` (`copy_course_content`)
//! - `GET /courses/:course_id/imports` (`intro`) and `/imports/list`
//!   (`index`): deprecated, both redirect to the content migrations page

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use canvas_core::yaml::RubyValue;
use canvas_db::migrations_rows::{self as db, ContentMigrationRow, NewContentMigration};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, encode_hwia, find_migration_plugin, iso8601, not_found, where_param,
    queue_content_migration, require_user, resolve_course, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::auth::Source;
use crate::routes::ported;

const COPY_TYPES: &[&str] = &[
    "assignment_groups",
    "assignments",
    "context_modules",
    "learning_outcomes",
    "quizzes",
    "assessment_question_banks",
    "folders",
    "attachments",
    "wiki_pages",
    "discussion_topics",
    "calendar_events",
    "context_external_tools",
    "learning_outcome_groups",
    "rubrics",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/courses/{course_id}/course_copy",
            ported(post(copy_course_content)),
        )
        .route(
            "/api/v1/courses/{course_id}/course_copy.json",
            ported(post(copy_course_content)),
        )
        .route(
            "/api/v1/courses/{course_id}/course_copy/{id}",
            ported(get(copy_course_status)),
        )
        .route("/courses/{course_id}/imports", ported(get(imports_redirect)))
        .route("/courses/{course_id}/imports/list", ported(get(imports_redirect)))
}

/// `intro` and `index`: `require_user`, `require_context`, then
/// `redirect_to course_content_migrations_url(@context)`.
async fn imports_redirect(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| async move {
        let Some(login) = &req.ctx.login else {
            let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
            return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie);
        };
        if login.pseudonym.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        // `api_find(Course.active, params[:course_id])`
        let pool = req.ctx.app.db.default_pool();
        let course = match crate::api::find::course_id_in(&req.ctx, super::strip_json(&course_id)).await? {
            Some(id) => canvas_db::nav_tabs::course(pool, id).await?.filter(|c| c.workflow_state != "deleted"),
            None => None,
        };
        let Some(course) = course else {
            let nf = crate::page::error_pages::NotFound::default();
            return crate::page::error_pages::render_not_found(&req, None, &headers, nf).await;
        };
        let to = format!("{}://{}/courses/{}/content_migrations", req.scheme, req.host, course.id);
        let xhr = crate::page::error_pages::is_xhr(&headers);
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&to)))
    })
    .await
}

async fn copy_course_status(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| status_action(call, course_id, id)).await
}

async fn copy_course_content(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| create_action(call, course_id)).await
}

fn convert_to_table_name(s: &str) -> &str {
    match s {
        "external_tools" => "context_external_tools",
        "files" => "attachments",
        "topics" => "discussion_topics",
        "modules" => "context_modules",
        "outcomes" => "learning_outcomes",
        other => other,
    }
}

async fn compute_migration_progress(
    pool: &canvas_db::PgPool,
    cm: &ContentMigrationRow,
    workflow_state_override: Option<&str>,
) -> Result<Option<f64>, canvas_db::Error> {
    let wf = workflow_state_override.unwrap_or(&cm.workflow_state);
    if wf == "created" {
        return Ok(None);
    }
    let mut mig_prog = cm.progress.unwrap_or(0.0);
    let for_course_copy = matches!(
        cm.migration_type.as_deref(),
        Some("course_copy_importer") | Some("master_course_import")
    );
    if for_course_copy {
        mig_prog *= 0.6;
        if let Some(ce) =
            db::find_content_export_for_migration(pool, cm.id, cm.source_course_id, cm.attachment_id)
                .await?
        {
            let export_prog = ce.progress.unwrap_or(0.0);
            mig_prog += export_prog * 0.4;
        }
    }
    Ok(Some(mig_prog))
}

async fn copy_status_json(
    call: &Call,
    cm: &ContentMigrationRow,
    course_id: i64,
    workflow_state_override: Option<&str>,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let raw_wf = workflow_state_override.unwrap_or(&cm.workflow_state);
    let progress = compute_migration_progress(pool, cm, workflow_state_override).await?;
    let mapped_wf = if raw_wf == "imported" {
        "completed"
    } else if raw_wf != "created" && raw_wf != "failed" {
        "started"
    } else {
        raw_wf
    };
    let mut obj = Map::new();
    obj.insert("id".into(), json!(cm.id));
    obj.insert("created_at".into(), json!(iso8601(cm.created_at)));
    obj.insert("workflow_state".into(), json!(mapped_wf));
    obj.insert(
        "progress".into(),
        match progress {
            Some(p) => json!(p),
            None => Value::Null,
        },
    );
    obj.insert(
        "status_url".into(),
        json!(format!("{}/api/v1/courses/{course_id}/course_copy/{}", call.origin, cm.id)),
    );
    Ok(Value::Object(obj))
}

async fn status_action(call: Call, course_id_raw: String, id_raw: String) -> Outcome {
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
                .is_some_and(|c| p.grants(c, me, "manage_course_content_add"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = db::find_course_copy_migration(pool, course.id, id).await? else {
        return Ok(not_found(&call));
    };
    Ok(call.json(copy_status_json(&call, &cm, course.id, None).await?))
}

async fn create_action(call: Call, course_id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(course) = resolve_course(&call, &course_id_raw).await? else {
        return Ok(not_found(&call));
    };
    if course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }

    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);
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
                .is_some_and(|c| p.grants(c, me, "manage_course_content_add"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let Some(src_raw) = call.params.get("source_course") else {
        return Ok(not_found(&call));
    };
    let Some(source_course) = resolve_course(&call, src_raw).await? else {
        return Ok(not_found(&call));
    };
    if source_course.workflow_state == "deleted" {
        return Ok(not_found(&call));
    }

    let has_only = call.params.has("only");
    let has_except = call.params.has("except");
    if has_only && has_except {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": "You can not use \"only\" and \"except\" options at the same time." }),
        )));
    }

    let mut copy_entries: Vec<(RubyValue, RubyValue)> =
        vec![(RubyValue::Symbol("everything".into()), RubyValue::Bool(false))];
    if has_only {
        for item in call.params.array("only") {
            let tbl = convert_to_table_name(&item);
            copy_entries.push((RubyValue::Symbol(format!("all_{tbl}")), RubyValue::Bool(true)));
        }
    } else if has_except {
        for t in COPY_TYPES {
            copy_entries.push((RubyValue::Symbol(format!("all_{t}")), RubyValue::Bool(true)));
        }
        for item in call.params.array("except") {
            let tbl = convert_to_table_name(&item);
            let sym = format!("all_{tbl}");
            let mut found = false;
            for (k, v) in &mut copy_entries {
                if matches!(k, RubyValue::Symbol(s) if s == &sym) {
                    *v = RubyValue::Bool(false);
                    found = true;
                    break;
                }
            }
            if !found {
                copy_entries.push((RubyValue::Symbol(sym), RubyValue::Bool(false)));
            }
        }
    } else {
        copy_entries[0].1 = RubyValue::Bool(true);
    }

    // Check source course rights: [:read, :read_as_admin], all_rights: true
    let src_scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(source_course.id)],
        accounts: vec![
            AccountId(source_course.account_id),
            AccountId(source_course.root_account_id),
        ],
        ..Default::default()
    };
    let mut src_perm = Perm::load(&call, &src_scope).await?;
    let can_read_src = src_perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(source_course.id))
                .is_some_and(|c| p.grants(c, me, "read") && p.grants(c, me, "read_as_admin"))
        })
        .await?;
    if !can_read_src {
        return Ok(unauthorized(&call));
    }

    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Session));
    let initiated_source = if in_app { "api_in_app" } else { "api" };
    let ms_entries = vec![
        (RubyValue::Str("copy_options".into()), RubyValue::Hash(copy_entries)),
        (
            RubyValue::Str("initiated_source".into()),
            RubyValue::Symbol(initiated_source.into()),
        ),
    ];
    let ms_yaml = encode_hwia(ms_entries);

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut cm = db::insert_content_migration(
        pool,
        &NewContentMigration {
            context_type: "Course",
            context_id: course.id,
            user_id: me_id,
            workflow_state: "created",
            migration_type: "course_copy_importer",
            migration_settings: Some(&ms_yaml),
            source_course_id: Some(source_course.id),
            root_account_id: course.root_account_id,
            started_at: None,
            finished_at: None,
            now,
        },
    )
    .await?;

    let plugin = find_migration_plugin("course_copy_importer").expect("course_copy_importer plugin");
    let root_acc = db::account_by_id(pool, course.root_account_id).await?;
    queue_content_migration(
        &call,
        &mut cm,
        plugin,
        root_acc.as_ref().and_then(|a| a.settings.as_deref()),
    )
    .await?;

    // Rails sets `cm.workflow_state = "created"` in memory right before rendering `copy_status_json`.
    Ok(call.json(copy_status_json(&call, &cm, course.id, Some("created")).await?))
}
