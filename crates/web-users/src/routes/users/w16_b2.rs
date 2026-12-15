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

use super::{Perm, decode_prefs_hash, pref_hash_get, pref_hash_set, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::error_pages::ErrorAt;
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

/// `DELETE /dashboard/account_notifications/:id` (`users#close_notification`).
pub async fn close_notification(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, Default::default());
        };
        // `AccountNotification.find(params[:id])`
        let nid = crate::api::find::find_id(&id)?.unwrap_or(0);
        let pool = call.ctx.app.db.default_pool();
        if !db::account_notification_exists(pool, nid).await? {
            return Err(Fallback::not_found_at(ErrorAt::default()));
        }
        let Some(user) = db::find_user(pool, me).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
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
        let body = super::model_json::user(pool, &zone, me, &stuck_refs, false).await.map_err(Fallback::after_write)?;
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
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, Default::default());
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
        // `@current_user.user_services.find(params[:id])`
        let sid = crate::api::find::find_id(&id)?.unwrap_or(0);
        let Some(service_name) = db::delete_user_service_for_user(pool, me, sid).await? else {
            // write-safety: nothing deleted when not found
            return Err(Fallback::not_found_at(ErrorAt::default()));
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
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, Default::default());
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
        let service = match service_name {
            Some("diigo") => super::diigo::register(&call, me, &parts).await?,
            _ => None,
        };
        let mut res = match service {
            Some(value) => call.json(value),
            None => call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": true })),
        };
        if !xhr {
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res.headers_mut()
                .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        } else if !res.status().is_success() {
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
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        let me = super::require_session_user(&call).await?;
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
        if call.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
            let locale = super::profile_api::effective_locale(&call).await?;
            let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
            return super::password_session_redirect_call(&call, &headers, referer, &locale);
        }
        if let Some(Param::Hash(user_prefs)) = call.params.value("user") {
            let Some(user) = db::find_user(pool, me).await? else {
                return Err(Fallback::NOT_FOUND);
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
            // `user.communication_channels.find(params[:channel_id])`
            let channel_id = match call.params.get("channel_id") {
                Some(raw) => crate::api::find::find_id(raw)?.unwrap_or(0),
                None => return Err(Fallback::not_found_at(ErrorAt::default())),
            };
            let Some(cc) = db::find_communication_channel_by_id(pool, me, channel_id).await? else {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            };
            let category = call.params.get("category");
            let frequency = call.params.get("frequency").unwrap_or("");
            let matching: Vec<db::NotificationRow> = db::list_all_notifications(pool)
                .await?
                .into_iter()
                .filter(|n| {
                    n.category
                        .as_deref()
                        .map(|c| c.to_ascii_lowercase().replace(' ', "_"))
                        .as_deref()
                        == category
                })
                .collect();
            if !matching.is_empty() && !matches!(frequency, "immediately" | "daily" | "weekly" | "never") {
                if xhr {
                    let mut res = call.error(ApiError::Json(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        json!({
                            "errors": { "base": "Unexpected error, ID: unknown" },
                            "status": "422 Unprocessable Content",
                        }),
                    ));
                    super::profile_api::sync_fresh_session(&call, &mut res).await?;
                    return Ok(res);
                }
                return Err(Fallback::RECORD_INVALID);
            }
            let now = call.ctx.clock.now_naive();
            for notif in &matching {
                db::upsert_notification_policy(pool, cc.id, notif.id, frequency, now).await?;
            }
        }
        let mut res = call.json(json!({}));
        apply_cache_buster(&mut res, xhr);
        super::profile_api::sync_fresh_session(&call, &mut res)
            .await
            .map_err(Fallback::after_write)?;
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
    let target_id = super::find_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    let Some(target) = db::find_user(pool, target_id).await? else {
        return Err(Fallback::NOT_FOUND);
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
        .map_err(crate::api::raised::db_err)?;
    if !can_merge {
        // no `@context`
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
    }
    let from_ids = db::list_splitable_merge_from_user_ids(pool, target_id).await?;
    let base = shell.base_url.trim_end_matches('/');
    let mut need_users = vec![target_id];
    need_users.extend(&from_ids);
    let rows = canvas_serializers::Rows::load(
        pool,
        &canvas_serializers::Need { users: need_users, ..Default::default() },
        root_id,
    )
    .await?;
    let mut sscope = rows.policy_scope(Some(me), root_id);
    sscope.accounts.push(AccountId(shell.site_admin));
    let sfacts = load_groups(pool, &sscope).await?;
    let mut sflags = PolicyFlags::new(&req.ctx.app.flags);
    let display_objs: Result<(Value, Vec<Value>), Fallback> = sflags
        .settle(&fenv, |f| {
            let p = Policy::new(&sfacts, f, now);
            let view = canvas_serializers::View {
                p: &p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin: base,
            };
            let render_one = |uid: i64| -> Result<Value, Fallback> {
                let mut m = view.user_display_json(uid, None, &[])?;
                // `js_env` stringifies integer `id`
                m.insert("id".into(), Value::String(uid.to_string()));
                Ok(Value::Object(m))
            };
            let target_obj = render_one(target_id)?;
            let from_objs: Vec<Value> = from_ids
                .iter()
                .filter(|id| rows.users.contains_key(id))
                .map(|&id| render_one(id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((target_obj, from_objs))
        })
        .await
        .map_err(crate::api::raised::db_err)?;
    let (user_obj, from_objs) = display_objs?;
    let mut env = Map::new();
    env.insert("ADMIN_SPLIT_USER".into(), user_obj);
    env.insert("ADMIN_SPLIT_URL".into(), json!(format!("{base}/api/v1/users/{}/split", target.id)));
    env.insert("ADMIN_SPLIT_USERS".into(), Value::Array(from_objs));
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
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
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
    let per_page = call.params.get("per_page").map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i).clamp(1, api::paginate::MAX_PER_PAGE);
    // `BookmarkedCollection.merge([Shard.current.id, leaf])`: a page's
    // bookmark is `[shard, [graded_at, id]]`
    let shard = db::default_shard_id(pool).await?.map_or_else(|| json!("default"), |id| json!(id));
    let (current, after) = match graded_page(&call, call.params.get("page")).await? {
        Ok(page) => page,
        Err(e) => return Ok(call.error(e)),
    };
    let mut all = db::user_graded_submissions_page(
        pool,
        target_id,
        only_current,
        only_published,
        after.as_ref().map(|(t, id)| (t.as_deref(), *id)),
        per_page + 1,
    )
    .await?;
    let mut next = None;
    if all.len() as i64 > per_page {
        all.truncate(per_page as usize);
        if let Some(&(id, _, _, at)) = all.last() {
            let at = at.map(|t| t.format("%Y-%m-%d %H:%M:%S%.6f").to_string());
            next = Some(format!("bookmark:{}", api::paginate::json_token_encode(&json!([shard, [at, id]]))));
        }
    }
    let slice: Vec<(i64, i64, i64)> = all.iter().map(|r| (r.0, r.1, r.2)).collect();
    let includes = call.params.array("include");

    let mut by_course: indexmap::IndexMap<i64, (Vec<i64>, Vec<i64>)> = indexmap::IndexMap::new();
    for &(sid, aid, cid) in &slice {
        let entry = by_course.entry(cid).or_default();
        entry.0.push(sid);
        if !entry.1.contains(&aid) {
            entry.1.push(aid);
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
    // `api_v1_user_submissions_url` keeps the path's id (`self`)
    let base_url = format!(
        "{}/api/v1/users/{}/graded_submissions",
        call.origin,
        crate::routes::pages::json::escape_url_segment(&id_raw)
    );
    let link = api::paginate::bookmark_link_header(&call.params, &base_url, per_page, current.as_deref(), next.as_deref());
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `params[:page]` for the merged graded submissions collection: the
/// current page token (`None` on the first page) and the leaf bookmark the
/// page starts after, or `InvalidPage`.
///
/// `CompositeCollection#validate` keeps any `[label, leaf]` with a leaf as
/// the current bookmark; the leaf restricts rows only when
/// `Plannable::Bookmarker#validate` takes it: `graded_at` nil or a string
/// `Time.zone.parse` reads, and an Integer id.
async fn graded_page(
    call: &Call,
    page: Option<&str>,
) -> Result<Result<(Option<String>, Option<(Option<String>, i64)>), ApiError>, Fallback> {
    let Some(page) = page else { return Ok(Ok((None, None))) };
    let Some(tok) = page.strip_prefix("bookmark:") else {
        if api::paginate::bookmark_page_invalid(page) {
            return Ok(Err(api::paginate::invalid_page()));
        }
        return Ok(Ok((None, None)));
    };
    let Some(Value::Array(b)) = api::paginate::json_token_decode(tok) else { return Ok(Ok((None, None))) };
    if b.len() != 2 || b[1].is_null() {
        return Ok(Ok((None, None)));
    }
    let current = format!("bookmark:{}", api::paginate::json_token_encode(&Value::Array(b.clone())));
    let leaf = match &b[1] {
        Value::Array(l) if l.len() == 2 => l,
        _ => return Ok(Ok((Some(current), None))),
    };
    let Some(id) = leaf[1].as_i64() else { return Ok(Ok((Some(current), None))) };
    let at = match &leaf[0] {
        Value::Null => None,
        Value::String(t) => {
            let zone = crate::time_parse::request_zone(&call.ctx).await?;
            match crate::time_parse::zone_parse(&zone, t, call.ctx.clock.now_naive()) {
                Ok(Some(_)) => Some(t.clone()),
                Ok(None) | Err(crate::time_parse::Invalid::Raised(_)) => return Ok(Ok((Some(current), None))),
                Err(e) => return Err(e.into()),
            }
        }
        _ => return Ok(Ok((Some(current), None))),
    };
    Ok(Ok((Some(current), Some((at, id)))))
}
