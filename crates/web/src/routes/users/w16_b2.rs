//! Batch 2 Wave 16 route-coverage ports for `users` and `profile`:
//! - `POST /api/v1/users/:id/clear_cache` (`users#clear_cache`)
//! - `DELETE /api/v1/users/:id` (`users#destroy`)
//! - `DELETE /dashboard/account_notifications/:id` (`users#close_notification`)
//! - `POST /profile/user_services` (`users#create_user_service`)
//! - `DELETE /profile/user_services/:id` (`users#delete_user_service`)
//! - `PUT /profile/communication_update` (`profile#communication_update`)
//! - `GET /users/:user_id/admin_split` (`users#admin_split`)
//! - `PUT/PATCH /accounts/:account_id/users/:id` (`users#update`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::users_rows as db;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{
    Perm, decode_prefs_hash, parse_local_id, parse_user_param, pref_hash_get, pref_hash_set,
    require_user, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::{self, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

fn require_session_user(call: &Call) -> Result<Option<i64>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(None);
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("non-api route bearer token"));
    }
    Ok(Some(login.user.id))
}

/// `DELETE /dashboard/account_notifications/:id` (`users#close_notification`).
pub async fn close_notification(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = require_session_user(&call)? else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let Ok(nid) = id.parse::<i64>() else {
            return Err(Fallback("users#close_notification non-numeric id"));
        };
        let pool = call.ctx.app.db.default_pool();
        if !db::account_notification_exists(pool, nid).await? {
            return Err(Fallback("users#close_notification not found"));
        }
        let Some(user) = db::find_user(pool, me).await? else {
            return Err(Fallback("users#close_notification missing user"));
        };
        let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let mut closed: Vec<Yaml> = match pref_hash_get(&prefs, "closed_notifications") {
            Some(Yaml::Symbol(s) | Yaml::Str(s)) if s == "external" => {
                match canvas_db::accounts_ext_rows::get_user_preference_value(
                    pool,
                    me,
                    "closed_notifications",
                )
                .await?
                {
                    Some(raw) => match canvas_core::yaml::decode(&raw) {
                        Ok(Yaml::Array(arr)) => arr,
                        _ => vec![],
                    },
                    None => vec![],
                }
            }
            Some(Yaml::Array(arr)) => arr.clone(),
            _ => vec![],
        };
        if !closed.iter().any(|v| matches!(v, Yaml::Int(x) if *x == nid)) {
            closed.push(Yaml::Int(nid));
        }
        let ext_yaml = canvas_core::yaml::encode(&Yaml::Array(closed));
        canvas_db::accounts_ext_rows::upsert_user_preference_value(
            pool,
            me,
            "closed_notifications",
            &ext_yaml,
        )
        .await?;
        pref_hash_set(&mut prefs, "closed_notifications", Yaml::Symbol("external".into()));
        let encoded = canvas_core::yaml::encode(&Yaml::Hash(prefs));
        db::update_user_preferences(pool, me, &encoded, call.ctx.clock.now_naive()).await?;
        let stuck_owned: Vec<String> = db::row_json(pool, "users", me)
            .await?
            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
            .and_then(|v| v.get("stuck_sis_fields").and_then(Value::as_str).map(str::to_string))
            .map(|s| s.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let stuck_refs: Vec<&str> = stuck_owned.iter().map(String::as_str).collect();
        let body = super::model_json::user(pool, me, &stuck_refs, false).await.map_err(Fallback::after_write)?;
        let mut res = call.json(body);
        apply_cache_buster(&mut res, xhr);
        Ok(res)
    })
    .await
}

/// `DELETE /profile/user_services/:id` (`users#delete_user_service`).
pub async fn delete_user_service(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = require_session_user(&call)? else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        if db::find_user(pool, me).await?.is_none_or(|u| u.workflow_state != "registered") {
            return super::registration_incomplete(&call, wants_json, xhr);
        }
        let scope = GroupScope {
            users: vec![UserId(me)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if perm.ask(|p| p.fake_student(UserId(me))).await? {
            // `reject_student_view_student`
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        let Ok(sid) = id.parse::<i64>() else {
            return Err(Fallback("users#delete_user_service non-numeric id"));
        };
        let Some(service_name) = db::delete_user_service_for_user(pool, me, sid).await? else {
            // write-safety: nothing deleted when not found
            return Err(Fallback("users#delete_user_service not found"));
        };
        if service_name == "google_drive" {
            // Rails also deletes `google_drive_tokens` from Rails.cache
            // (already deleted row; cache key is only used by gdrive OAuth).
        }
        let mut res = call.json(json!({ "deleted": true }));
        apply_cache_buster(&mut res, xhr);
        Ok(res)
    })
    .await
}

/// `POST /profile/user_services` (`users#create_user_service`).
pub async fn create_user_service(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = require_session_user(&call)? else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        if db::find_user(pool, me).await?.is_none_or(|u| u.workflow_state != "registered") {
            return super::registration_incomplete(&call, wants_json, xhr);
        }
        let scope = GroupScope {
            users: vec![UserId(me)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if perm.ask(|p| p.fake_student(UserId(me))).await? {
            // `reject_student_view_student`
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        let service_name = match call.params.value("user_service") {
            Some(Param::Hash(h)) => h.get("service").and_then(Param::text),
            _ => None,
        };
        if service_name == Some("diigo") {
            return Err(Fallback("users#create_user_service diigo external HTTP"));
        }
        let mut res = call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": true }));
        if !xhr {
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res.headers_mut()
                .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        } else {
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        }
        Ok(res)
    })
    .await
}

/// `PUT /profile/communication_update` (`profile#communication_update`).
pub async fn communication_update(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = require_session_user(&call)? else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        let root_id = call.ctx.domain_root_account.id;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if perm.ask(|p| p.fake_student(UserId(me))).await? {
            // `reject_student_view_student`
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        if let Some(Param::Hash(user_prefs)) = call.params.value("user") {
            let Some(user) = db::find_user(pool, me).await? else {
                return Err(Fallback("profile#communication_update missing user"));
            };
            let allow_scores = perm
                .ask(|p| p.account(AccountId(root_id)).settings.not_false("allow_sending_scores_in_emails"))
                .await?;
            let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
            for (k, v) in user_prefs {
                let bool_val = v.text() == Some("true");
                match k.as_str() {
                    "send_scores_in_emails" if allow_scores => {
                        pref_hash_set(&mut prefs, "send_scores_in_emails", Yaml::Bool(bool_val));
                    }
                    "no_submission_comments_inbox" | "send_observed_names_in_notifications" => {
                        pref_hash_set(&mut prefs, k, Yaml::Bool(bool_val));
                    }
                    _ => {}
                }
            }
            let encoded = canvas_core::yaml::encode(&Yaml::Hash(prefs));
            db::update_user_preferences(pool, me, &encoded, call.ctx.clock.now_naive()).await?;
        // write-safety-reset: the preferences write is in the other branch
        } else {
            let Some(channel_raw) = call.params.get("channel_id") else {
                return Err(Fallback("profile#communication_update missing channel_id"));
            };
            let Ok(channel_id) = channel_raw.parse::<i64>() else {
                return Err(Fallback("profile#communication_update non-numeric channel_id"));
            };
            let Some(category) = call.params.get("category") else {
                return Err(Fallback("profile#communication_update missing category"));
            };
            let Some(frequency) = call.params.get("frequency") else {
                return Err(Fallback("profile#communication_update missing frequency"));
            };
            if !matches!(frequency, "immediately" | "daily" | "weekly" | "never") {
                return Err(Fallback("profile#communication_update invalid frequency"));
            }
            let Some(cc) = db::find_communication_channel_by_id(pool, me, channel_id).await? else {
                return Err(Fallback("profile#communication_update channel not found"));
            };
            let matching: Vec<db::NotificationRow> = db::list_all_notifications(pool)
                .await?
                .into_iter()
                .filter(|n| {
                    n.category.as_deref().is_some_and(|c| {
                        c.to_ascii_lowercase().replace(' ', "_") == category
                    })
                })
                .collect();
            let now = call.ctx.clock.now_naive();
            for notif in &matching {
                db::upsert_notification_policy(pool, cc.id, notif.id, frequency, now).await?;
            }
        }
        let mut res = call.json(json!({}));
        apply_cache_buster(&mut res, xhr);
        Ok(res)
    })
    .await
}

/// `GET /users/:user_id/admin_split` (`users#admin_split`).
pub async fn admin_split(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| admin_split_page(r, user_id, headers)).await
}

async fn admin_split_page(req: Req, user_id_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(target) = db::find_user(pool, target_id).await? else {
        return Err(Fallback("admin_split user not found"));
    };
    let me = shell.user.id;
    let root_id = shell.root.id;
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        accounts: vec![AccountId(shell.site_admin), AccountId(root_id)],
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let can_merge = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "merge")
        })
        .await
        .map_err(|_| Fallback("admin_split policy"))?;
    if !can_merge {
        // no `@context`
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
    }
    let from_ids = db::list_splitable_merge_from_user_ids(pool, target_id).await?;
    if !from_ids.is_empty() {
        return Err(Fallback("admin_split non-empty merge_data"));
    }
    if target.avatar_image_url.is_some() {
        return Err(Fallback("admin_split custom avatar"));
    }
    let base = shell.base_url.trim_end_matches('/');
    let display_name = target.short_name.as_deref().or(target.name.as_deref()).unwrap_or("");
    let anon_id = {
        const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let mut n = target.id as u64;
        if n == 0 {
            "0".to_string()
        } else {
            let mut buf = Vec::new();
            while n > 0 {
                buf.push(DIGITS[(n % 36) as usize] as char);
                n /= 36;
            }
            buf.into_iter().rev().collect()
        }
    };
    let user_obj = json!({
        "id": target.id.to_string(),
        "anonymous_id": anon_id,
        "display_name": display_name,
        "avatar_image_url": format!("{base}/images/messages/avatar-50.png"),
        "html_url": format!("{base}/users/{}", target.id),
        "pronouns": target.pronouns,
    });
    let mut env = Map::new();
    env.insert("ADMIN_SPLIT_USER".into(), user_obj);
    env.insert("ADMIN_SPLIT_URL".into(), json!(format!("{base}/api/v1/users/{}/split", target.id)));
    env.insert("ADMIN_SPLIT_USERS".into(), json!([]));
    let page = Page {
        title: Some("Split Merged Users".into()),
        js_bundles: vec!["admin_split"],
        env,
        content: "<h1>Split Merged Users</h1>\n<div id='admin_split'></div>".into(),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `GET /api/v1/users/:id/graded_submissions` (`users#user_graded_submissions`).
pub async fn user_graded_submissions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| user_graded_submissions_action(call, id)).await
}

async fn user_graded_submissions_action(call: Call, id_raw: String) -> Result<Response, Fallback> {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = parse_user_param(&id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read_grades"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let only_current = call.params.boolean("only_current_enrollments");
    let only_published = call.params.boolean("only_published_assignments");
    let per_page: usize = call
        .params
        .get("per_page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(10)
        .clamp(1, 100) as usize;
    if !matches!(call.params.get("page"), None | Some("") | Some("first")) {
        return Err(Fallback("graded_submissions bookmark page"));
    }
    let all = db::user_graded_submission_ids(pool, target_id, only_current, only_published).await?;
    if all.len() > per_page {
        return Err(Fallback("graded_submissions multi-page bookmark"));
    }
    let slice = &all[..];
    let includes = call.params.array("include");

    let mut by_course: indexmap::IndexMap<i64, (Vec<i64>, Vec<i64>)> = indexmap::IndexMap::new();
    for (sid, aid, cid) in slice {
        let entry = by_course.entry(*cid).or_default();
        entry.0.push(*sid);
        if !entry.1.contains(aid) {
            entry.1.push(*aid);
        }
    }
    let mut rendered = std::collections::HashMap::new();
    for (cid, (sids, aids)) in by_course {
        let batch = crate::routes::submissions::render_submissions_batch(
            &call,
            cid,
            &sids,
            &aids,
            &[target_id],
            &includes,
            None,
            &[],
            false,
        )
        .await?;
        rendered.extend(batch);
    }
    let out: Vec<Value> = slice
        .iter()
        .filter_map(|(sid, _, _)| rendered.remove(sid))
        .collect();
    let base_url = format!("{}/api/v1/users/{target_id}/graded_submissions", call.origin);
    let q = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if q.is_empty() {
        format!("{base_url}?")
    } else {
        format!("{base_url}?{q}&")
    };
    let first_url = format!("{prefix}page=first&per_page={per_page}");
    let link = format!(
        "<{first_url}>; rel=\"current\",<{first_url}>; rel=\"first\",<{first_url}>; rel=\"last\""
    );
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}
