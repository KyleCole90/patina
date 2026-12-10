//! `MicrosoftSync::GroupsController`:
//! - `GET    /api/v1/courses/{course_id}/microsoft_sync/group`
//! - `POST   /api/v1/courses/{course_id}/microsoft_sync/group`
//! - `DELETE /api/v1/courses/{course_id}/microsoft_sync/group`
//! - `POST   /api/v1/courses/{course_id}/microsoft_sync/schedule_sync`

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store::{self as gdb, MicrosoftSyncGroupRow};
use canvas_flags::{Env, Target};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self as ruby_jobs, RubyValue, Sender};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

const MAX_ENROLLMENT_OWNERS: i64 = 100;
const MAX_ENROLLMENT_MEMBERS: i64 = 25_000;
const DEFAULT_COOLDOWN_SECS: i64 = 90 * 60;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/courses/{course_id}/microsoft_sync/group",
            ported(get(show).post(create).delete(destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/microsoft_sync/group.json",
            ported(get(show).post(create).delete(destroy)),
        )
        .route(
            "/api/v1/courses/{course_id}/microsoft_sync/schedule_sync",
            ported(post(sync)),
        )
        .route(
            "/api/v1/courses/{course_id}/microsoft_sync/schedule_sync.json",
            ported(post(sync)),
        )
}

type Outcome = Result<Response, Fallback>;

struct CheckedCourse {
    course_id: i64,
    root_account_id: i64,
    me: i64,
    site_admin_id: Option<i64>,
    can_view_error_reports: bool,
}

async fn check_before_actions(call: &Call, raw_course: &str) -> Result<Result<CheckedCourse, Response>, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    // 1. `require_context`
    let Some(course_id) = crate::api::find::course_id(call, raw_course).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let Some(course) = gdb::find_course(pool, course_id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let root_account_id = course.root_account_id;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);

    // 2. `validate_user_permissions`: `authorized_action(course, @current_user, :update)`
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let mut accounts = vec![AccountId(root_account_id)];
    if let Some(sa) = site_admin_id {
        accounts.push(AccountId(sa));
    }
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(me)],
            courses: vec![CourseId(course_id)],
            accounts,
        },
    )
    .await?;
    let now = call.ctx.clock.now_naive();
    let (can_update, can_view_error_reports) = PolicyFlags::new(env.registry)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            let c = &facts.courses[&CourseId(course_id)];
            let upd = p.grants(c, Some(UserId(me)), "update");
            let ver = site_admin_id.is_some_and(|sa| p.grants(p.account(AccountId(sa)), Some(UserId(me)), "view_error_reports"));
            (upd, ver)
        })
        .await?;
    if !can_update {
        return Ok(Err(call.error(ApiError::Unauthorized)));
    }

    // 3. `require_feature`: `course.root_account.feature_enabled?(:microsoft_group_enrollments_syncing)`
    let root_target = Target::load(&env, ContextRef::Account(root_account_id))
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    if !env.feature_enabled(&root_target, "microsoft_group_enrollments_syncing").await? {
        return Ok(Err(call.error(ApiError::NotFound)));
    }

    // 4. `require_integration_available`: `course.root_account.settings[:microsoft_sync_enabled]`
    let settings_yaml = gdb::account_settings_yaml(pool, root_account_id).await?;
    let enabled = settings_yaml
        .as_deref()
        .and_then(|raw| canvas_core::yaml::decode(raw).ok())
        .is_some_and(|val| yaml_truthy_key(&val, "microsoft_sync_enabled"));
    if !enabled {
        return Ok(Err(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["Integration not available"] }),
        ))));
    }

    Ok(Ok(CheckedCourse {
        course_id,
        root_account_id,
        me,
        site_admin_id,
        can_view_error_reports,
    }))
}

fn yaml_truthy_key(val: &canvas_core::yaml::Value, key: &str) -> bool {
    use canvas_core::yaml::Value as Y;
    let entries = match val {
        Y::Hash(e) | Y::HashWithIndifferentAccess(e) => e,
        _ => return false,
    };
    for (k, v) in entries {
        let matched = match k {
            Y::Str(s) | Y::Symbol(s) => s == key,
            _ => false,
        };
        if matched {
            return !matches!(v, Y::Nil | Y::Bool(false));
        }
    }
    false
}

fn deserialize_last_error(raw: Option<&str>) -> Value {
    let Some(s) = raw else {
        return Value::Null;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(s) else {
        return json!(s);
    };
    let Some(obj) = parsed.as_object() else {
        return json!(s);
    };
    if !obj.contains_key("class") {
        return json!(s);
    }
    if let Some(msg) = obj.get("public_message").and_then(|v| v.as_str()) {
        let mut out = msg.to_string();
        if let Some(interp) = obj.get("public_interpolated_values").and_then(|v| v.as_object()) {
            for (k, v) in interp {
                let rep = match v {
                    Value::String(sv) => sv.clone(),
                    other => other.to_string(),
                };
                out = out.replace(&format!("%{{{k}}}"), &rep);
            }
        }
        return json!(out);
    }
    json!("Microsoft Sync has encountered an internal error.")
}

fn yaml_to_json(val: &canvas_core::yaml::Value) -> Value {
    use canvas_core::yaml::Value as Y;
    match val {
        Y::Nil => Value::Null,
        Y::Bool(b) => json!(b),
        Y::Int(i) => json!(i),
        Y::Float(f) => json!(f),
        Y::Str(s) | Y::Symbol(s) | Y::BigDecimal(s) => json!(s),
        Y::Array(arr) => Value::Array(arr.iter().map(yaml_to_json).collect()),
        Y::Hash(pairs) | Y::HashWithIndifferentAccess(pairs) => {
            let mut m = Map::new();
            for (k, v) in pairs {
                let ks = match k {
                    Y::Str(s) | Y::Symbol(s) => s.clone(),
                    other => yaml_to_json(other).to_string(),
                };
                m.insert(ks, yaml_to_json(v));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

fn localize_debug_info(raw: Option<&str>) -> Value {
    let Some(raw) = raw else {
        return Value::Null;
    };
    let Ok(val) = canvas_core::yaml::decode(raw) else {
        return Value::Null;
    };
    let json_val = yaml_to_json(&val);
    let Some(arr) = json_val.as_array() else {
        return Value::Null;
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            return Value::Null;
        };
        let mut m = obj.clone();
        let data = m.remove("data");
        if let Some(Value::String(msg)) = m.get("msg").cloned() {
            let mut localized = msg;
            if let Some(Value::Object(d)) = data {
                for (k, v) in d {
                    let rep = match v {
                        Value::String(sv) => sv,
                        other => other.to_string(),
                    };
                    localized = localized.replace(&format!("%{{{k}}}"), &rep);
                }
            }
            m.insert("msg".into(), Value::String(localized));
        }
        out.push(Value::Object(m));
    }
    Value::Array(out)
}

fn group_json(g: &MicrosoftSyncGroupRow, can_view_error_reports: bool) -> Value {
    let t = |dt: Option<chrono::NaiveDateTime>| canvas_serializers::time(dt);
    let mut m = Map::new();
    m.insert("id".into(), json!(g.id));
    m.insert("course_id".into(), json!(g.course_id));
    m.insert("workflow_state".into(), json!(g.workflow_state));
    m.insert("last_synced_at".into(), t(g.last_synced_at));
    m.insert("last_manually_synced_at".into(), t(g.last_manually_synced_at));
    m.insert("last_error".into(), deserialize_last_error(g.last_error.as_deref()));
    m.insert("root_account_id".into(), json!(g.root_account_id));
    m.insert("created_at".into(), t(Some(g.created_at)));
    m.insert("updated_at".into(), t(Some(g.updated_at)));
    m.insert("ms_group_id".into(), json!(g.ms_group_id));
    if can_view_error_reports {
        m.insert("last_error_report_id".into(), json!(g.last_error_report_id));
        m.insert("debug_info".into(), localize_debug_info(g.debug_info.as_deref()));
    } else {
        // `groups_controller.rb:252`: `json[:debug_info] = localize_debug_info(json[:debug_info])`
        // sets `"debug_info": null` even when excluded from `as_json`.
        m.insert("debug_info".into(), Value::Null);
    }
    Value::Object(m)
}

async fn show(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, course_id)).await
}

async fn show_action(call: Call, raw_course: String) -> Outcome {
    let chk = match check_before_actions(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(grp) = gdb::find_microsoft_sync_group(pool, chk.course_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(group_json(&grp, chk.can_view_error_reports)))
}

async fn create(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, course_id)).await
}

async fn create_action(call: Call, raw_course: String) -> Outcome {
    let chk = match check_before_actions(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();

    // `check_for_already_existing_group`
    let existing = gdb::find_microsoft_sync_group(pool, chk.course_id, true).await?;
    if let Some(ref g) = existing {
        if g.workflow_state != "deleted" {
            let mut res = StatusCode::CONFLICT.into_response();
            res.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("text/html"),
            );
            return Ok(res);
        }
    }

    // `check_for_enrollment_limits`
    let owners = gdb::count_microsoft_sync_relevant_users(pool, chk.course_id, true, MAX_ENROLLMENT_OWNERS + 1).await?;
    if owners > MAX_ENROLLMENT_OWNERS {
        let msg = format!(
            "This course has too many teachers or other owner-type enrollments to be synced. \
             Microsoft 365 allows a maximum of {MAX_ENROLLMENT_OWNERS} owners in a Team."
        );
        return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": msg }))));
    }
    let members = gdb::count_microsoft_sync_relevant_users(pool, chk.course_id, false, MAX_ENROLLMENT_MEMBERS + 1).await?;
    if members > MAX_ENROLLMENT_MEMBERS {
        let msg = format!(
            "This course has too many enrolled users to be synced. \
             Microsoft 365 allows a maximum of {MAX_ENROLLMENT_MEMBERS} members in a Team."
        );
        return Ok(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": msg }))));
    }

    let now = call.ctx.clock.now_naive();
    let grp = match existing {
        Some(g) => gdb::restore_microsoft_sync_group(pool, g.id, now).await?,
        None => gdb::create_microsoft_sync_group(pool, chk.course_id, chk.root_account_id, now).await?,
    };
    Ok(call.enc.render(StatusCode::CREATED, group_json(&grp, chk.can_view_error_reports)))
}

async fn destroy(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| destroy_action(call, course_id)).await
}

async fn destroy_action(call: Call, raw_course: String) -> Outcome {
    let chk = match check_before_actions(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(grp) = gdb::find_microsoft_sync_group(pool, chk.course_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    gdb::soft_delete_microsoft_sync_group(pool, grp.id, call.ctx.clock.now_naive()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn sync(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| sync_action(call, course_id)).await
}

async fn sync_action(call: Call, raw_course: String) -> Outcome {
    let chk = match check_before_actions(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut grp) = gdb::find_microsoft_sync_group(pool, chk.course_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let now = call.ctx.clock.now_naive();

    // `require_cooldown`
    let is_sa_user = match chk.site_admin_id {
        Some(sa) => gdb::is_site_admin_account_user(pool, sa, chk.me).await?,
        None => false,
    };
    if !is_sa_user && !matches!(grp.workflow_state.as_str(), "pending" | "errored") {
        if let Some(last) = grp.last_manually_synced_at {
            let cooldown = gdb::setting_get(pool, "msft_sync.manual_sync_cooldown")
                .await?
                .and_then(|v| v.trim().parse::<i64>().ok())
                .unwrap_or(DEFAULT_COOLDOWN_SECS);
            if now.and_utc().timestamp() - last.and_utc().timestamp() < cooldown {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": ["Not enough time elapsed since last manual sync"] }),
                )));
            }
        }
    }

    // `require_currently_not_syncing`
    if matches!(grp.workflow_state.as_str(), "running" | "retrying") {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": ["A sync job is already running for the specified group"] }),
        )));
    }

    let shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby_jobs::shard_id_from_default(shard);
    let global_id = shard * 10_000_000_000_000 + grp.id;
    let strand_name = format!("MicrosoftSync::StateMachineJob:MicrosoftSync::Group:{global_id}");
    let opts = ruby_jobs::RubyOptions {
        queue: ruby_jobs::CANVAS_QUEUE.into(),
        priority: priority::NORMAL,
        strand: Strand::One(strand_name.clone()),
        shard_id,
        ..Default::default()
    };
    let pm = ruby_jobs::PerformableMethod {
        object: ruby_jobs::Target::Object {
            class: "MicrosoftSync::StateMachineJob".into(),
            ivars: vec![
                (
                    RubyValue::Str("job_state_record".into()),
                    RubyValue::ActiveRecord {
                        class: "MicrosoftSync::Group".into(),
                        id: grp.id,
                    },
                ),
                (
                    RubyValue::Str("steps_object".into()),
                    RubyValue::Object {
                        class: "MicrosoftSync::SyncerSteps".into(),
                        ivars: vec![(
                            RubyValue::Str("group".into()),
                            RubyValue::ActiveRecord {
                                class: "MicrosoftSync::Group".into(),
                                id: grp.id,
                            },
                        )],
                    },
                ),
                (RubyValue::Str("strand".into()), RubyValue::Str(strand_name)),
            ],
        },
        method: "run".into(),
        args: vec![RubyValue::Nil, RubyValue::Nil],
        kwargs: vec![],
        sender: Sender::SelfObject,
        fail_cb: None,
        permanent_fail_cb: None,
    };

    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    ruby_jobs::enqueue(&mut *tx, &ruby_jobs::RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if gdb::mark_microsoft_sync_manual_scheduled(&mut *tx, grp.id, now)
        .await
        .map_err(Fallback::after_write)?
    {
        grp.workflow_state = "manually_scheduled".into();
        grp.last_manually_synced_at = Some(now);
    } else {
        grp.workflow_state = "deleted".into();
    }
    tx.commit().await?;

    Ok(call.json(group_json(&grp, chk.can_view_error_reports)))
}
