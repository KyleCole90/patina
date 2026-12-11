//! `CollaborationsController` web actions: `destroy` (`DELETE`, or `POST` with
//! `_method=delete`, from `ui/features/collaborations/jquery/index.js`) and `show`.

use crate::page::error_pages::ErrorAt;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::groups_collab_store::{self as gdb, CollaborationFullRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use super::collab_conf::check_collaborations_configured;
use super::collab_conf_html::yaml_get_str_pub;
use super::{ContextObj, Outcome, api_prologue, find_course, find_group, local_id, proxy_with_reason, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::courses::{Perm, accept_language, unauthorized};
use canvas_core::yaml::{self, RubyValue};

#[derive(Clone, Copy)]
enum Kind {
    Course,
    Group,
}

fn wants_json(req: &Request) -> bool {
    let p = req.uri().path();
    p.ends_with(".json")
        || p.starts_with("/api/")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
}

/// `CollaborationsController#create`: creates an EtherPad collaboration
/// (including author collaborator, `StreamItem`, `update_members`, and
/// `Collaboration Invitation` notifications).
pub async fn create(State(app): State<AppState>, Path(raw_ctx): Path<String>, req: Request) -> Response {
    let kind = if req.uri().path().starts_with("/groups/") {
        Kind::Group
    } else {
        Kind::Course
    };
    let html = !wants_json(&req);
    let headers = req.headers().clone();
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| async move {
        let logged_in = call.ctx.login.is_some();
        let res = create_action(call, kind, raw_ctx, html, xhr, headers).await?;
        if logged_in {
            Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
        } else {
            Ok(res)
        }
    })
    .await
}

fn collab_param_ids(call: &Call, key: &str) -> Result<Vec<i64>, Fallback> {
    let mut out = Vec::new();
    let collect = |v: &crate::api::Param, out: &mut Vec<i64>| -> Result<(), Fallback> {
        match v {
            crate::api::Param::List(items) => {
                for item in items {
                    if let Some(s) = item.text() {
                        if let Ok(id) = s.trim().parse::<i64>() {
                            out.push(id);
                        }
                    }
                }
            }
            crate::api::Param::Hash(map) => {
                for val in map.values() {
                    if let Some(s) = val.text() {
                        if let Ok(id) = s.trim().parse::<i64>() {
                            out.push(id);
                        }
                    }
                }
            }
            crate::api::Param::Null => {}
            other => {
                if let Some(s) = other.text() {
                    if let Ok(id) = s.trim().parse::<i64>() {
                        out.push(id);
                    }
                }
            }
        }
        Ok(())
    };
    if let Some(v) = call.params.value(key) {
        collect(v, &mut out)?;
    }
    if let Some(v) = call.params.value(&format!("{key}[]")) {
        collect(v, &mut out)?;
    }
    Ok(out)
}

fn collab_stream_yaml(
    id: i64,
    collab_type: &str,
    class_name: &str,
    user_id: i64,
    context_id: i64,
    context_type: &str,
    uuid: &str,
    description: Option<&str>,
    title: &str,
    context_code: &str,
    root_account_id: i64,
    context_short_name: &str,
    user_short_name: Option<&str>,
    now: chrono::NaiveDateTime,
) -> String {
    let s = |v: &str| RubyValue::Str(v.to_string());
    let opt = |v: Option<&str>| v.map_or(RubyValue::Nil, |v| RubyValue::Str(v.to_string()));
    let time = canvas_jobs::ruby::naive_utc_to_yaml_time(now);
    let zone = RubyValue::Object {
        class: "ActiveSupport::TimeZone".into(),
        ivars: vec![(s("name"), s("Etc/UTC"))],
    };
    let created = RubyValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (s("utc"), RubyValue::Anchor(1, Box::new(RubyValue::Time(time)))),
            (s("zone"), RubyValue::Anchor(2, Box::new(zone))),
            (s("time"), RubyValue::Time(time)),
        ],
    };
    let updated = RubyValue::Object {
        class: "ActiveSupport::TimeWithZone".into(),
        ivars: vec![
            (s("utc"), RubyValue::Alias(1)),
            (s("zone"), RubyValue::Alias(2)),
            (s("time"), RubyValue::Time(time)),
        ],
    };
    let entries = vec![
        ("id", RubyValue::Int(id)),
        ("collaboration_type", s(collab_type)),
        ("document_id", RubyValue::Nil),
        ("user_id", RubyValue::Int(user_id)),
        ("context_id", RubyValue::Int(context_id)),
        ("context_type", s(context_type)),
        ("url", RubyValue::Nil),
        ("uuid", s(uuid)),
        ("data", RubyValue::Nil),
        ("created_at", created),
        ("updated_at", updated),
        ("description", opt(description)),
        ("title", s(title)),
        ("workflow_state", s("active")),
        ("deleted_at", RubyValue::Nil),
        ("context_code", s(context_code)),
        ("type", s(class_name)),
        ("resource_link_lookup_uuid", RubyValue::Nil),
        ("root_account_id", RubyValue::Int(root_account_id)),
        ("users", RubyValue::Array(vec![])),
        ("context_short_name", s(context_short_name)),
        ("user_short_name", opt(user_short_name)),
    ];
    yaml::encode_ruby(&RubyValue::Hash(entries.into_iter().map(|(k, v)| (s(k), v)).collect()))
}

async fn create_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    html: bool,
    xhr: bool,
    headers: axum::http::HeaderMap,
) -> Outcome {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    if call.params.has("contentItems") || call.params.has("become_user_id") {
        return Err(Fallback("collaborations create contentItems"));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call);

    // 1. `require_context`
    let (ctx_type, ctx_id, account_id, root_account_id, ctx_obj) = match kind {
        Kind::Course => {
            let c = match find_course(&call, &raw_ctx).await? {
                Ok(c) => c,
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            };
            ("Course", c.id, c.account_id, c.root_account_id, Some(ContextObj::Course(c)))
        }
        Kind::Group => {
            let g = match find_group(&call, &raw_ctx).await? {
                Ok(g) => g,
                Err(_) => return Err(Fallback::not_found_at(ErrorAt::default())),
            };
            let ra = g.root_account_id;
            ("Group", g.id, g.account_id, ra, None)
        }
    };
    let ctx_path = match kind {
        Kind::Course => format!("/courses/{ctx_id}"),
        Kind::Group => format!("/groups/{ctx_id}"),
    };

    // 2. `require_collaborations_configured`
    if !check_collaborations_configured(&call, ctx_type, ctx_id, account_id).await? {
        return super::before::collaborations_not_configured(&call, &ctx_path).await;
    }

    // 3. `reject_student_view_student`
    if let Some(uid) = me {
        if gdb::user_has_student_view_enrollment(pool, uid).await? {
            if html {
                return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
            }
            return crate::routes::modules::web_unauthorized(&call, true);
        }
    }

    // 4. `authorized_action`: `:create` + `:create_collaborations`
    let Some(me) = me else {
        if html && !xhr {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        return crate::routes::modules::web_unauthorized(&call, true);
    };
    let can_create = match &ctx_obj {
        Some(c) => {
            let mut perm = Perm::load(&call, &c.scope(Some(me))).await?;
            perm.ask(|p| c.grants(p, Some(UserId(me)), "create_collaborations")).await?
        }
        None => {
            let scope = GroupScope { users: vec![UserId(me)], groups: vec![ctx_id], ..Default::default() };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                p.facts
                    .group_facts
                    .groups
                    .get(&ctx_id)
                    .is_some_and(|pg| p.grants(pg, Some(UserId(me)), "create_collaborations"))
            })
            .await?
        }
    };
    if !can_create {
        if html && !xhr {
            return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return crate::routes::modules::web_unauthorized(&call, true);
    }

    // 5. `params.require(:collaboration)`
    let has_collab = matches!(call.params.value("collaboration"), Some(crate::api::Param::Hash(m)) if !m.is_empty())
        || call.params.value("collaboration[collaboration_type]").is_some()
        || call.params.value("collaboration[title]").is_some()
        || call.params.value("collaboration[description]").is_some()
        || call.params.value("collaboration[url]").is_some();
    if !has_collab {
        return Err(Fallback::parameter_missing_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
    }
    let field = |name: &str| -> Result<Option<String>, Fallback> {
        match call.params.value(&format!("collaboration[{name}]")) {
            None => Ok(None),
            Some(crate::api::Param::Null) => Ok(Some(String::new())),
            Some(p) => p.text().map(|t| Some(t.to_string())).ok_or(Fallback("collaboration param shape")),
        }
    };
    let collab_type = field("collaboration_type")?.unwrap_or_default();
    let title = field("title")?.unwrap_or_default();
    let description = field("description")?;

    // 6. `Collaboration.typed_collaboration_instance`
    let plugins = gdb::enabled_collab_plugins(pool).await?;
    let mut matched_etherpad: Option<String> = None;
    let mut matched_gdocs = false;
    for p in &plugins {
        if p.name == "etherpad" && collab_type == "EtherPad" {
            matched_etherpad = Some(yaml_get_str_pub(p.settings.as_deref(), "domain").unwrap_or_default());
        } else if p.name == "google_drive" && collab_type == "Google Docs" {
            matched_gdocs = true;
        }
    }
    if matched_gdocs {
        return Err(Fallback("collaborations create Google Docs"));
    }
    let Some(domain) = matched_etherpad else {
        let mut res = StatusCode::BAD_REQUEST.into_response();
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/html"),
        );
        return Ok(res);
    };

    // 7. Model validations (`title` presence + max 255, `description` max 512KB)
    let mut errs: Vec<(&str, &str, &str)> = Vec::new();
    if title.trim().is_empty() {
        errs.push(("title", "can't be blank", "blank"));
    } else if title.chars().count() > 255 {
        errs.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    }
    if description.as_deref().is_some_and(|d| d.chars().count() > 512 * 1024) {
        errs.push(("description", "is too long (maximum is 524288 characters)", "too_long"));
    }
    if !errs.is_empty() {
        if html {
            let loc = format!("{}{ctx_path}/collaborations", call.origin);
            return super::before::flash_redirect_with(
                &call.ctx.app.cookie_key,
                call.ctx.clock.now().timestamp(),
                &headers,
                &loc,
                "error",
                "Collaboration creation failed",
                false,
            );
        }
        let body = crate::api::error::record_errors(&errs);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
    }

    // 8. Members & notification check before writing
    let raw_user_ids = collab_param_ids(&call, "user")?;
    let raw_group_ids = collab_param_ids(&call, "group")?;
    let mut invited_users = match kind {
        Kind::Course => gdb::course_potential_collaborator_ids_in(pool, ctx_id, &raw_user_ids).await?,
        Kind::Group => gdb::group_potential_collaborator_ids_in(pool, ctx_id, &raw_user_ids).await?,
    };
    invited_users.retain(|u| *u != me);
    let invited_groups = match kind {
        Kind::Course => gdb::course_groups_in(pool, ctx_id, &raw_group_ids).await?,
        Kind::Group => Vec::new(),
    };
    // Plan Collaboration Invitation broadcasts before writing (`Collaborator` broadcast policy).
    let mut user_collab_plans: std::collections::HashMap<i64, (canvas_db::notify_store::Notification, canvas_db::notify_store::Plan)> =
        std::collections::HashMap::new();
    let mut group_collab_plans: std::collections::HashMap<i64, (canvas_db::notify_store::Notification, canvas_db::notify_store::Plan)> =
        std::collections::HashMap::new();
    let collab_ctx_name = if (!invited_users.is_empty() || !invited_groups.is_empty())
        && gdb::notification_exists(pool, "Collaboration Invitation").await?
    {
        let course_active_users: Option<std::collections::HashSet<i64>> = if ctx_type == "Course" {
            Some(canvas_db::notify_w21_rows::course_collab_eligible_user_ids(pool, ctx_id).await?)
        } else {
            None
        };
        for &uid in &invited_users {
            if course_active_users.as_ref().is_none_or(|s| s.contains(&uid)) {
                if let Some(p) = crate::notifications::plan(pool, "Collaboration Invitation", &[uid], root_account_id).await? {
                    user_collab_plans.insert(uid, p);
                }
            }
        }
        for &gid in &invited_groups {
            let mut gusers = canvas_db::notify_w21_rows::group_accepted_user_ids(pool, gid).await?;
            gusers.retain(|u| *u != me && course_active_users.as_ref().is_none_or(|s| s.contains(u)));
            if !gusers.is_empty() {
                if let Some(p) = crate::notifications::plan(pool, "Collaboration Invitation", &gusers, root_account_id).await? {
                    group_collab_plans.insert(gid, p);
                }
            }
        }
        let table = if ctx_type == "Group" { "groups" } else { "courses" };
        Some(canvas_db::notify_store::names(pool, table, &[ctx_id]).await?.pop().unwrap_or_default())
    } else {
        None
    };

    // 9. Preload metadata before first write
    let author_gmail = gdb::user_gmail(pool, me).await?;
    let mut invited_gmails = Vec::with_capacity(invited_users.len());
    for uid in &invited_users {
        invited_gmails.push((*uid, gdb::user_gmail(pool, *uid).await?));
    }
    let context_short = gdb::context_short_name(pool, ctx_type, ctx_id).await?;
    let user_short = gdb::user_short_name(pool, me).await?;

    let now = call.ctx.clock.now_naive();
    let uuid = super::conf_writes::securish_uuid();
    let doc_url = format!("http://{domain}/i-{uuid}");
    let context_code = format!("{}_{ctx_id}", ctx_type.to_ascii_lowercase());

    let mut tx = pool.begin().await?;
    let collab_id = gdb::insert_collaboration(
        &mut *tx,
        &gdb::NewCollaboration {
            title: &title,
            description: description.as_deref(),
            url: None,
            collaboration_type: "EtherPad",
            class_name: "EtherpadCollaboration",
            user_id: me,
            context_type: ctx_type,
            context_id: ctx_id,
            context_code: &context_code,
            uuid: &uuid,
            root_account_id,
            now,
        },
    )
    .await?;
    gdb::insert_collaborator_user(&mut *tx, collab_id, me, author_gmail.as_deref(), now).await?;
    let stream_data = collab_stream_yaml(
        collab_id,
        "EtherPad",
        "EtherpadCollaboration",
        me,
        ctx_id,
        ctx_type,
        &uuid,
        description.as_deref(),
        &title,
        &context_code,
        root_account_id,
        &context_short,
        user_short.as_deref(),
        now,
    );
    gdb::insert_collaboration_stream_item(&mut *tx, collab_id, ctx_type, ctx_id, &stream_data, me, now).await?;
    gdb::update_collaboration_url(&mut *tx, collab_id, &doc_url, ctx_type, ctx_id, now).await?;
    for (uid, gmail) in &invited_gmails {
        gdb::insert_collaborator_user(&mut *tx, collab_id, *uid, gmail.as_deref(), now).await?;
    }
    for gid in &invited_groups {
        gdb::insert_collaborator_group(&mut *tx, collab_id, *gid, now).await?;
    }
    tx.commit().await?;

    if let Some(ctx_name) = collab_ctx_name {
        let base = crate::notifications::base_url(&call.ctx);
        let collab_rows = canvas_db::notify_w21_rows::collaborator_rows_for_collab(pool, collab_id).await?;
        let gmail_map: std::collections::HashMap<i64, Option<String>> = invited_gmails.into_iter().collect();
        for (cid, uid_opt, gid_opt) in collab_rows {
            if let Some(uid) = uid_opt {
                if let Some((n, p)) = user_collab_plans.remove(&uid) {
                    let rendered = if p.deliveries.is_empty() {
                        Vec::new()
                    } else {
                        let gmail = gmail_map.get(&uid).and_then(|o| o.as_deref());
                        let r = crate::notifications_w21::collaboration_invitation(
                            &base,
                            ctx_type,
                            ctx_id,
                            &ctx_name,
                            collab_id,
                            &title,
                            user_short.as_deref(),
                            "EtherPad",
                            gmail,
                        );
                        vec![r; p.deliveries.len()]
                    };
                    canvas_db::notify_store::write(pool, &n, &p, "Collaborator", cid, Some(root_account_id), &rendered, now).await?;
                }
            } else if let Some(gid) = gid_opt {
                if let Some((n, p)) = group_collab_plans.remove(&gid) {
                    let rendered = if p.deliveries.is_empty() {
                        Vec::new()
                    } else {
                        let r = crate::notifications_w21::collaboration_invitation(
                            &base,
                            ctx_type,
                            ctx_id,
                            &ctx_name,
                            collab_id,
                            &title,
                            user_short.as_deref(),
                            "EtherPad",
                            None,
                        );
                        vec![r; p.deliveries.len()]
                    };
                    canvas_db::notify_store::write(pool, &n, &p, "Collaborator", cid, Some(root_account_id), &rendered, now).await?;
                }
            }
        }
    }

    if html {
        return Ok(crate::redirect::found(&doc_url));
    }
    let collab = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let member_ids: Vec<String> = gdb::collaborator_user_ids(pool, collab_id)
        .await?
        .into_iter()
        .map(|o| o.map_or_else(String::new, |id| id.to_string()))
        .collect();
    let obj = collaboration_create_json(&collab, &member_ids.join(","));
    Ok(call.json(json!({ "collaboration": obj })))
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve(app, req, Kind::Course, ctx, id, false).await
}

pub async fn course_method_override(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return super::collab_update::update_html(app, req, false, ctx, id).await;
    }
    serve(app, req, Kind::Course, ctx, id, true).await
}

pub async fn group_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve(app, req, Kind::Group, ctx, id, false).await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::collab_update::update_html(app, req, false, ctx, id).await
}

pub async fn group_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::collab_update::update_html(app, req, true, ctx, id).await
}

pub async fn group_method_override(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return super::collab_update::update_html(app, req, true, ctx, id).await;
    }
    serve(app, req, Kind::Group, ctx, id, true).await
}

async fn serve(app: AppState, req: Request, kind: Kind, ctx: String, id: String, overridden: bool) -> Response {
    if !wants_json(&req) {
        return proxy_with_reason(app, req, "collaborations web write HTML redirect").await;
    }
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| async move {
        if overridden {
            let method = call.params.get("_method").map(str::to_ascii_lowercase);
            match method.as_deref() {
                Some("delete") => {}
                Some("put") | Some("patch") => return Err(Fallback("collaborations web update")),
                _ => return Err(Fallback::method_override_or_no_route(method.as_deref())),
            }
        }
        let me = viewer_id(&call);
        let pool = call.ctx.app.db.default_pool().clone();
        let res = destroy_action(call, kind, ctx, id, lang, xhr, headers, path).await?;
        with_user_id(res, &pool, me).await
    })
    .await
}

async fn destroy_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    xhr: bool,
    headers: axum::http::HeaderMap,
    path: String,
) -> Outcome {
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, &path).await? {
        return Ok(res);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let collab_id = local_id(&raw_id)?;

    // require_context, require_collaborations_configured, reject_student_view_student
    let (ctx_type, ctx_id, account_id) = match kind {
        Kind::Course => {
            let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            ("Course", course.id, course.account_id)
        }
        Kind::Group => {
            let group = find_group(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            ("Group", group.id, group.account_id)
        }
    };
    if !check_collaborations_configured(&call, ctx_type, ctx_id, account_id).await? {
        let path = format!("/{}s/{ctx_id}", ctx_type.to_ascii_lowercase());
        return super::before::collaborations_not_configured(&call, &path).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        // `reject_student_view_student`; only JSON reaches here
        return crate::routes::modules::web_unauthorized(&call, true);
    }

    let Some(collab) = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id).await? else {
        if !xhr {
            return Err(Fallback::not_found_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return Ok(web_not_found());
    };

    // `Collaboration` policy `:delete`
    let (ctx_delete, ctx_create) = match kind {
        Kind::Course => {
            let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            let ctx = ContextObj::Course(course);
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            perm.ask(|p| {
                (
                    ctx.grants(p, Some(UserId(me)), "manage_course_content_delete"),
                    ctx.grants(p, Some(UserId(me)), "create_collaborations"),
                )
            })
            .await?
        }
        Kind::Group => {
            let scope = GroupScope {
                users: vec![UserId(me)],
                groups: vec![ctx_id],
                ..Default::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                let pg = &p.facts.group_facts.groups[&ctx_id];
                (
                    p.grants(pg, Some(UserId(me)), "manage_course_content_delete"),
                    p.grants(pg, Some(UserId(me)), "create_collaborations"),
                )
            })
            .await?
        }
    };
    let is_author = collab.user_id == Some(me);
    if !(ctx_delete || (is_author && ctx_create)) {
        return Ok(unauthorized(&call));
    }

    if collab.kind.as_deref() == Some("GoogleDocsCollaboration")
        && crate::routes::submissions::value_to_boolean(call.params.get("delete_doc"))
    {
        return Err(Fallback("collaboration delete_doc Google Drive call"));
    }
    if collab.uuid.is_none() {
        return Err(Fallback("collaboration without uuid (assign_uuid)"));
    }
    if let Some(author) = collab.user_id {
        if !gdb::collaboration_has_author_row(pool, collab.id, author).await? {
            return Err(Fallback("collaboration author missing a collaborator row"));
        }
    }
    let data = data_json(collab.data.as_deref())?;

    let now = call.ctx.clock.now_naive();
    gdb::soft_delete_collaboration(pool, collab.id, ctx_type, ctx_id, now).await?;

    let mut after = collab;
    after.workflow_state = "deleted".into();
    after.deleted_at = Some(now);
    after.updated_at = now;
    Ok(call.json(json!({ "collaboration": collaboration_as_json(&after, data) })))
}

/// `serialize :data`: Rails stores a YAML scalar (Google Docs writes a JSON string).
fn data_json(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(raw) = raw else { return Ok(Value::Null) };
    crate::api::raised::yaml_as_json(&crate::api::raised::yaml(raw)?)
}

/// `Collaboration#as_json(methods: [:collaborator_ids], permissions: ...)` on
/// a freshly created collaboration: columns in PostgreSQL table order, followed
/// by `collaborator_ids` and `permissions`.
fn collaboration_create_json(c: &CollaborationFullRow, collaborator_ids: &str) -> Value {
    let t = |v: Option<chrono::NaiveDateTime>| canvas_serializers::time(v);
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("collaboration_type".into(), json!(c.collaboration_type));
    m.insert("document_id".into(), json!(c.document_id));
    m.insert("user_id".into(), json!(c.user_id));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("url".into(), json!(c.url));
    m.insert("data".into(), Value::Null);
    m.insert("created_at".into(), t(Some(c.created_at)));
    m.insert("updated_at".into(), t(Some(c.updated_at)));
    m.insert("description".into(), json!(c.description));
    m.insert("title".into(), json!(c.title));
    m.insert("workflow_state".into(), json!(c.workflow_state));
    m.insert("deleted_at".into(), t(c.deleted_at));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("resource_link_lookup_uuid".into(), json!(c.resource_link_lookup_uuid));
    m.insert("root_account_id".into(), json!(c.root_account_id));
    m.insert("collaborator_ids".into(), json!(collaborator_ids));
    m.insert(
        "permissions".into(),
        json!({ "read": true, "create": true, "update": true, "delete": true }),
    );
    Value::Object(m)
}

/// `Collaboration#as_json` (every column except `serialization_excludes` `uuid` and the STI `type`).
fn collaboration_as_json(c: &CollaborationFullRow, data: Value) -> Value {
    // Rails emits the attributes `destroy` and the before_save hooks wrote first
    // (context_id, workflow_state, deleted_at, context_code, root_account_id), then the rest.
    let t = |v: Option<chrono::NaiveDateTime>| canvas_serializers::time(v);
    let mut m = Map::new();
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("workflow_state".into(), json!(c.workflow_state));
    m.insert("deleted_at".into(), t(c.deleted_at));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("root_account_id".into(), json!(c.root_account_id));
    m.insert("id".into(), json!(c.id));
    m.insert("collaboration_type".into(), json!(c.collaboration_type));
    m.insert("document_id".into(), json!(c.document_id));
    m.insert("user_id".into(), json!(c.user_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("url".into(), json!(c.url));
    m.insert("data".into(), data);
    m.insert("created_at".into(), t(Some(c.created_at)));
    m.insert("updated_at".into(), t(Some(c.updated_at)));
    m.insert("description".into(), json!(c.description));
    m.insert("title".into(), json!(c.title));
    m.insert("resource_link_lookup_uuid".into(), json!(c.resource_link_lookup_uuid));
    Value::Object(m)
}

/// Rails' web 404 for an XHR request (`ActiveRecord::RecordNotFound` in `rescue_action_in_public`).
fn web_not_found() -> Response {
    use axum::http::{HeaderValue, StatusCode, header};
    use axum::response::IntoResponse;
    let body = json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" });
    let mut res = (StatusCode::NOT_FOUND, body.to_string()).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// `CollaborationsController#show` for a course. Ported: a Google Docs collaboration the
/// viewer may read but has no `google_drive` user service for, which redirects to the
/// OAuth flow. Opening a document (`authorize_user`, LTI launches) stays with Rails.
pub async fn course_show(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let path_and_query = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        let me = viewer_id(&call);
        let pool = call.ctx.app.db.default_pool().clone();
        let mut res = show_action(call, ctx, id, lang, path_and_query, headers).await?;
        if res.status() == axum::http::StatusCode::FOUND {
            use axum::http::{HeaderValue, header};
            let h = res.headers_mut();
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        with_user_id(res, &pool, me).await
    })
    .await
}

async fn show_action(
    call: Call,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    path_and_query: String,
    headers: axum::http::HeaderMap,
) -> Outcome {
    let path = path_and_query.split('?').next().unwrap_or("");
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, path).await? {
        return Ok(res);
    }
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // masquerading is answered below, after the read check
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let masquerading = call.ctx.login.as_ref().is_some_and(|l| l.real.is_some());
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let collab_id = local_id(&raw_id)?;
    let course = find_course(&call, &raw_ctx)
        .await?
        .map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
    if !check_collaborations_configured(&call, "Course", course.id, course.account_id).await? {
        return super::before::collaborations_not_configured(&call, &format!("/courses/{}", course.id)).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        return Err(Fallback("collaborations student view"));
    }
    let Some(collab) = gdb::find_context_collaboration(pool, "Course", course.id, collab_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, Some("collaborations"))));
    };
    if collab.kind.as_deref() != Some("GoogleDocsCollaboration") {
        return Err(Fallback("collaborations HTML page / LTI redirect"));
    }
    // `Collaboration` policy `:read`
    let ctx = ContextObj::Course(course.clone());
    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (edit, delete) = perm
        .ask(|p| {
            (
                ctx.grants(p, Some(UserId(me)), "manage_course_content_edit"),
                ctx.grants(p, Some(UserId(me)), "manage_course_content_delete"),
            )
        })
        .await?;
    let can_read = collab.user_id == Some(me)
        || edit
        || delete
        || gdb::user_is_collaborator(pool, collab.id, me).await?;
    if !can_read {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, Some("collaborations"))));
    }
    // `GoogleDrive::MasqueradingException` (captured at :warn, so no ErrorReport)
    if masquerading {
        // write-safety: this branch returns
        gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
        return masquerade_flash_redirect(&call, &headers, course.id);
    }
    // `valid_user?`: Google Docs needs the viewer's google_drive service
    if collab.user_id.is_some() && gdb::user_has_any_google_drive_service(pool, me).await? {
        return Err(Fallback("collaborations HTML page / LTI redirect"));
    }
    gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
    let return_to: String =
        form_urlencoded::byte_serialize(format!("{}{path_and_query}", call.origin).as_bytes()).collect();
    let location = format!("{}/oauth?return_to={return_to}&service=google_drive", call.origin);
    Ok(crate::redirect::found(&location))
}

/// `flash[:error]` and a redirect to the course's collaborations list.
fn masquerade_flash_redirect(call: &Call, headers: &axum::http::HeaderMap, course_id: i64) -> Outcome {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = "Viewing a collaboration while acting as another user is not permitted.";
    let msg = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![("error", msg)])),
        ]),
    );
    let mut res = crate::redirect::found(&format!("{}/courses/{course_id}/collaborations", call.origin));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(res)
}

/// `ApplicationController#set_response_headers`: `X-Canvas-User-Id` for a logged-in user.
async fn with_user_id(mut res: Response, pool: &canvas_db::PgPool, me: Option<i64>) -> Outcome {
    if let Some(uid) = me {
        let global = canvas_db::default_shard_id(pool).await? * 10_000_000_000_000 + uid;
        res.headers_mut().insert("x-canvas-user-id", axum::http::HeaderValue::from(global));
    }
    Ok(res)
}
