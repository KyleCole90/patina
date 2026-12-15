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
use super::{content_item, drive::Drive};
use super::collab_conf_html::yaml_get_str_pub;
use super::{ContextObj, Outcome, api_prologue, find_course, find_group, local_id, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::courses::{Perm, accept_language, unauthorized};
use canvas_core::yaml::{self, RubyValue};

#[derive(Clone, Copy)]
pub(super) enum Kind {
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

/// `CollaborationsController#create`: creates a document or tool collaboration
/// (including author collaborator, `StreamItem`, `update_members`, and
/// `Collaboration Invitation` notifications).
pub async fn create(State(app): State<AppState>, Path(raw_ctx): Path<String>, req: Request) -> Response {
    let kind = if req.uri().path().starts_with("/groups/") {
        Kind::Group
    } else {
        Kind::Course
    };
    let path = req.uri().path().to_owned();
    let html = !wants_json(&req);
    let headers = req.headers().clone();
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, &path).await? { return Ok(res); }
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
    collab_type: Option<&str>,
    url: Option<&str>,
    data: &Value,
    lookup: Option<&str>,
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
        ("collaboration_type", opt(collab_type)),
        ("document_id", RubyValue::Nil),
        ("user_id", RubyValue::Int(user_id)),
        ("context_id", RubyValue::Int(context_id)),
        ("context_type", s(context_type)),
        ("url", opt(url)),
        ("uuid", s(uuid)),
        ("data", crate::routes::speedgrader::common::json_to_ruby_yaml(data)),
        ("created_at", created),
        ("updated_at", updated),
        ("description", opt(description)),
        ("title", s(title)),
        ("workflow_state", s("active")),
        ("deleted_at", RubyValue::Nil),
        ("context_code", s(context_code)),
        ("type", s(class_name)),
        ("resource_link_lookup_uuid", opt(lookup)),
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
        return crate::routes::modules::web_unauthorized(&call, true)
            .map(crate::routes::auth::login_redirect::halted_before_cache_buster);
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

    save_document(&call, kind, ctx_id, root_account_id, me, None, true, true, html, &headers).await
}

fn missing_drive_token(ctx_type: &'static str, ctx_id: i64) -> crate::after_write::RubyError {
    crate::after_write::note_context(ctx_type, ctx_id);
    crate::after_write::note_error_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations")));
    crate::after_write::RubyError {
        class: "GoogleDrive::NoTokenError",
        message: "User does not have a valid Google Docs token".into(),
    }
}

pub(super) fn document_errors(title: &str, description: Option<&str>) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut errs: Vec<(&str, &str, &str)> = Vec::new();
    if title.trim().is_empty() {
        errs.push(("title", "can't be blank", "blank"));
    } else if title.chars().count() > 255 {
        errs.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    }
    if description.is_some_and(|d| d.chars().count() > 512 * 1024) {
        errs.push(("description", "is too long (maximum is 524288 characters)", "too_long"));
    }
    errs
}

/// `generate_document`'s `save!` raises `RecordInvalid`, which Rails
/// rescues as an unreported 422 page on an HTML request.
pub(super) fn invalid_update(at: ErrorAt, html: bool) -> Outcome {
    if html {
        crate::after_write::note_error_at(at);
        return Err(Fallback::RECORD_INVALID);
    }
    Ok(web_error(axum::http::StatusCode::UNPROCESSABLE_ENTITY))
}

/// `generate_document` saves the attributes before `update_members`.
/// The latter only broadcasts invitations for collaborators it adds.
#[allow(clippy::too_many_arguments)]
pub(super) async fn save_document(
    call: &Call,
    kind: Kind,
    ctx_id: i64,
    root_account_id: i64,
    me: i64,
    old: Option<&CollaborationFullRow>,
    can_create: bool,
    can_delete: bool,
    html: bool,
    headers: &axum::http::HeaderMap,
) -> Outcome {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    let pool = call.ctx.app.db.default_pool();
    let ctx_type = match kind { Kind::Course => "Course", Kind::Group => "Group" };
    let ctx_path = format!("/{}s/{ctx_id}", ctx_type.to_ascii_lowercase());
    let item = call.params.get("contentItems").map(serde_json::from_str::<Value>).transpose()
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?
        .and_then(|items| items.get(0).cloned()).filter(|v| !matches!(v, Value::Null | Value::Bool(false)));
    let creator = call.ctx.login.as_ref().and_then(|l| l.real.as_ref()).map_or(me, |real| real.user.id);
    let author = if item.is_some() || old.is_none() { Some(creator) } else { old.and_then(|c| c.user_id) };
    let mut data = match &item {
        Some(v) => v.clone(),
        None => data_json(old.and_then(|c| c.data.as_deref()))?,
    };
    // 5. `params.require(:collaboration)`
    let has_collab = matches!(call.params.value("collaboration"), Some(crate::api::Param::Hash(m)) if !m.is_empty())
        || call.params.value("collaboration[collaboration_type]").is_some()
        || call.params.value("collaboration[title]").is_some()
        || call.params.value("collaboration[description]").is_some()
        || call.params.value("collaboration[url]").is_some();
    if !has_collab && item.is_none() {
        return Err(Fallback::parameter_missing_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
    }
    // Strong parameters silently drop unpermitted nested fields.
    let field = |name: &str, previous: Option<&str>| -> Option<String> {
        if let Some(item) = &item {
            let key = if name == "description" { "text" } else { name };
            return item[key].as_str().map(str::to_owned);
        }
        match call.params.value(&format!("collaboration[{name}]")) {
            Some(crate::api::Param::Null) => None,
            p => p.and_then(crate::api::Param::text).or(previous).map(str::to_string),
        }
    };
    let collab_type = match old {
        Some(c) if c.kind.as_deref() == Some("EtherpadCollaboration") => "EtherPad".to_string(),
        Some(c) if c.kind.as_deref() == Some("ExternalToolCollaboration") => "ExternalTool".to_string(),
        Some(c) if c.kind.as_deref() == Some("GoogleDocsCollaboration") => "Google Docs".to_string(),
        Some(c) => c.collaboration_type.clone().unwrap_or_default(),
        None if item.is_some() => "ExternalTool".to_owned(),
        None => field("collaboration_type", None).unwrap_or_default(),
    };
    let title = field("title", old.map(|c| c.title.as_str())).unwrap_or_default();
    let description = field("description", old.and_then(|c| c.description.as_deref()));
    let external = (old.is_some() || item.is_some()) && collab_type == "ExternalTool";
    let url = if item.is_some() || old.is_some() { field("url", old.and_then(|c| c.url.as_deref())) } else { None };
    let mut lookup = old.and_then(|c| c.resource_link_lookup_uuid.clone());
    let mut selected = None;
    if item.is_some() && let Some(id) = call.params.get("tool_id").filter(|s| !s.trim().is_empty()) {
        let controls = crate::routes::lti::Env::new(call).await?.account_flag(root_account_id, "lti_registrations_next").await?;
        let tool = content_item::tool(pool, ctx_type, ctx_id, controls, url.as_deref().unwrap_or_default(), Some(id.parse().unwrap_or(0))).await?;
        let Some(tool) = tool else {
            let mime = if html { "text/html" } else { "application/json" };
            return Ok((StatusCode::BAD_REQUEST, [(axum::http::header::CONTENT_TYPE, mime)]).into_response());
        };
        selected = Some(tool.id);
    }

    // 6. `Collaboration.typed_collaboration_instance`
    let plugins = gdb::enabled_collab_plugins(pool).await?;
    let mut matched_etherpad: Option<String> = None;
    let mut matched_gdocs = old.is_some() && collab_type == "Google Docs";
    for p in &plugins {
        if p.name == "etherpad" && collab_type == "EtherPad" {
            matched_etherpad = Some(yaml_get_str_pub(p.settings.as_deref(), "domain").unwrap_or_default());
        } else if p.name == "google_drive" && collab_type == "Google Docs" {
            matched_gdocs = true;
        }
    }
    let refresh = match author {
        Some(uid) if matched_gdocs => match canvas_db::google_drive_rows::google_drive_tokens(pool, uid).await? {
            Some((Some(refresh), Some(_))) => Some(refresh),
            _ => None,
        },
        _ => None,
    };
    if matched_gdocs && author.is_some() && refresh.is_none() && old.is_some_and(|c| c.document_id.is_none()) {
        let error = missing_drive_token(ctx_type, ctx_id);
        return Err(Fallback::raised(error.class, error.message));
    }
    let Some(domain) = matched_etherpad.or_else(|| (matched_gdocs || external || url.is_some()).then(String::new)) else {
        let mut res = StatusCode::BAD_REQUEST.into_response();
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/html"),
        );
        return Ok(res);
    };

    // 7. Model validations (`title` presence + max 255, `description` max 512KB)
    let mut errs = document_errors(&title, description.as_deref());
    if external && url.as_deref().is_none_or(|s| s.trim().is_empty()) {
        errs.push(("url", "can't be blank", "blank"));
    }
    if !errs.is_empty() {
        let invalid = old.map(|_| invalid_update(ErrorAt::new(ctx_type, ctx_id, Some("collaborations")), html));
        if let Some(id) = selected {
            content_item::link(call, ctx_type, ctx_id, root_account_id, id, url.as_deref(), item.as_ref(), lookup.as_deref()).await?;
        }
        content_item::callback(call, item.as_ref(), false).await?;
        if let Some(response) = invalid { return response; }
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
            ).map_err(Fallback::after_write);
        }
        let body = crate::api::error::record_errors(&errs);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, body));
    }

    // 8. Members & notification check before writing
    let (mut raw_user_ids, raw_group_ids) = match &item {
        Some(item) => content_item::visibility(pool, item).await?,
        None => (collab_param_ids(call, "user")?, collab_param_ids(call, "group")?),
    };
    if old.is_none() && creator != me { raw_user_ids.push(me); }
    let mut invited_users = match kind {
        Kind::Course => gdb::course_potential_collaborator_ids_in(pool, ctx_id, &raw_user_ids).await?,
        Kind::Group => gdb::group_potential_collaborator_ids_in(pool, ctx_id, &raw_user_ids).await?,
    };
    let mut invited_groups = match kind {
        Kind::Course => gdb::course_groups_in(pool, ctx_id, &raw_group_ids).await?,
        Kind::Group => Vec::new(),
    };
    let current = if let Some(c) = old {
        canvas_db::notify_w21_rows::collaborator_rows_for_collab(pool, c.id).await?
    } else {
        vec![]
    };
    invited_users.retain(|u| Some(*u) != author && !current.iter().any(|r| r.1 == Some(*u)));
    invited_groups.retain(|g| !current.iter().any(|r| r.2 == Some(*g)));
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
            gusers.retain(|u| Some(*u) != author && course_active_users.as_ref().is_none_or(|s| s.contains(u)));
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
    let author_gmail = match author {
        Some(id) if matched_gdocs => gdb::drive_service_id(pool, id).await?,
        Some(id) => gdb::user_gmail(pool, id).await?,
        None => None,
    };
    let mut invited_gmails = Vec::with_capacity(invited_users.len());
    for uid in &invited_users {
        let service = if matched_gdocs { gdb::drive_service_id(pool, *uid).await? } else { gdb::user_gmail(pool, *uid).await? };
        invited_gmails.push((*uid, service));
    }
    let context_short = gdb::context_short_name(pool, ctx_type, ctx_id).await?;
    let user_short = match author {
        Some(id) => gdb::user_short_name(pool, id).await?,
        None => None,
    };

    let now = call.ctx.clock.now_naive();
    let uuid = old.and_then(|c| c.uuid.clone()).unwrap_or_else(super::conf_writes::securish_uuid);
    let drive_url = url.clone();
    let mut doc_url = url.unwrap_or_else(|| format!("http://{domain}/i-{uuid}"));
    let service = if matched_gdocs { "Google Docs" } else if external { "Collaboration" } else { "EtherPad" };
    let context_code = format!("{}_{ctx_id}", ctx_type.to_ascii_lowercase());

    let mut remove = Vec::new();
    let mut add = Vec::new();
    if matched_gdocs && refresh.is_some() {
        let previous: Vec<_> = current.iter().filter_map(|r| r.1).collect();
        let groups: Vec<_> = current.iter().filter_map(|r| r.2).collect();
        for uid in gdb::drive_members(pool, &previous, &groups).await? {
            if Some(uid) != author && let Some(id) = gdb::drive_service_id(pool, uid).await? {
                remove.push(id);
            }
        }
        let mut users = raw_user_ids.clone();
        users.extend(author);
        add = gdb::drive_emails(pool, &users, &raw_group_ids).await?;
    }

    if let Some(id) = selected {
        lookup = Some(content_item::link(call, ctx_type, ctx_id, root_account_id, id, Some(&doc_url), item.as_ref(), lookup.as_deref()).await?);
    }
    let mut tx = pool.begin().await?;
    let collab_id = if let Some(c) = old {
        let updated_url = if matched_gdocs { drive_url.as_deref() } else { Some(doc_url.as_str()) };
        let add_author = author.filter(|_| !current.iter().any(|r| r.1 == author))
            .map(|id| (id, author_gmail.as_deref()));
        gdb::edit_collaboration(&mut tx, c, &title, description.as_deref(), &uuid, updated_url, add_author, now).await?;
        if !matched_gdocs {
            let mut keep_users = raw_user_ids.clone();
            keep_users.extend(author);
            gdb::retain_collaborators(&mut tx, c.id, &keep_users, &raw_group_ids, ctx_type, ctx_id, now).await?;
        }
        c.id
    } else {
        let class_name = if external { "ExternalToolCollaboration" } else if matched_gdocs { "GoogleDocsCollaboration" } else { "EtherpadCollaboration" };
        let collab_id = gdb::insert_collaboration(
            &mut *tx,
            &gdb::NewCollaboration {
                title: &title,
                description: description.as_deref(),
                url: external.then_some(doc_url.as_str()),
                collaboration_type: &collab_type,
                class_name,
                user_id: creator,
                context_type: ctx_type,
                context_id: ctx_id,
                context_code: &context_code,
                uuid: &uuid,
                root_account_id,
                now,
            },
        )
        .await?;
        gdb::insert_collaborator_user(&mut *tx, collab_id, creator, author_gmail.as_deref(), now).await?;
        let stream_data = collab_stream_yaml(
            collab_id,
            (!external).then_some(collab_type.as_str()),
            external.then_some(doc_url.as_str()),
            &data,
            lookup.as_deref(),
            class_name,
            creator,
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
        gdb::insert_collaboration_stream_item(&mut *tx, collab_id, ctx_type, ctx_id, &stream_data, creator, now).await?;
        if !matched_gdocs {
            gdb::update_collaboration_url(&mut *tx, collab_id, &doc_url, ctx_type, ctx_id, now).await?;
        }
        collab_id
    };
    if let Some(item) = &item {
        let raw = yaml::encode_ruby(&crate::routes::speedgrader::common::json_to_ruby_yaml(item));
        gdb::set_content_item(&mut tx, collab_id, creator, &raw, lookup.as_deref()).await?;
    }
    let mut drive_doc = None;
    if matched_gdocs && author.is_some() {
        // A create is committed before initialize_document runs. On an
        // update with no document the remote create precedes save!.
        let existing_doc = old.and_then(|c| c.document_id.as_deref());
        let saved = old.is_none() || existing_doc.is_some();
        if saved {
            if old.is_some() { gdb::touch_context(&mut tx, ctx_type, ctx_id, now).await?; }
            tx.commit().await?;
            tx = pool.begin().await?;
        }
        let Some(token) = refresh else {
            return Ok(api::committed_exception(missing_drive_token(ctx_type, ctx_id), None));
        };
        crate::after_write::note_context(ctx_type, ctx_id);
        crate::after_write::note_error_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations")));
        let drive = match Drive::connect(call, &token).await {
            Ok(drive) => drive,
            Err(e) => return Ok(api::committed_exception(e, None)),
        };
        let doc = match existing_doc {
            Some(id) => id.to_owned(),
            None => {
                let name = if title.is_empty() { "Instructure Doc" } else { &title };
                let (id, link, raw) = match drive.create(name).await {
                    Ok(created) => created,
                    Err(e) => return Ok(api::committed_exception(e, None)),
                };
                let encoded = yaml::encode_ruby(&RubyValue::Str(raw.clone()));
                gdb::set_drive_document(&mut tx, collab_id, &id, &link, &encoded, now).await?;
                gdb::touch_context(&mut tx, ctx_type, ctx_id, now).await?;
                tx.commit().await?;
                tx = pool.begin().await?;
                doc_url = link;
                data = Value::String(raw);
                id
            }
        };
        for id in remove {
            if let Err(e) = drive.remove(&doc, &id).await {
                return Ok(api::committed_exception(e, None));
            }
        }
        if old.is_some() {
            let mut keep = raw_user_ids;
            keep.extend(author);
            gdb::retain_collaborators(&mut tx, collab_id, &keep, &raw_group_ids, ctx_type, ctx_id, now).await?;
        }
        drive_doc = Some((drive, doc));
    } else if matched_gdocs && !current.is_empty() {
        tx.commit().await?;
        return Err(Fallback::after_write(Fallback::nil_method("id")));
    }
    for (uid, gmail) in &invited_gmails {
        gdb::insert_collaborator_user(&mut *tx, collab_id, *uid, gmail.as_deref(), now).await?;
    }
    for gid in &invited_groups {
        gdb::insert_collaborator_group(&mut *tx, collab_id, *gid, now).await?;
    }
    tx.commit().await?;

    content_item::callback(call, item.as_ref(), true).await.map_err(Fallback::after_write)?;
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
                            service,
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
                            service,
                            None,
                        );
                        vec![r; p.deliveries.len()]
                    };
                    canvas_db::notify_store::write(pool, &n, &p, "Collaborator", cid, Some(root_account_id), &rendered, now).await?;
                }
            }
        }
    }

    if let Some((drive, doc)) = drive_doc {
        for email in add {
            if let Err(e) = drive.add(&doc, &email).await {
                if old.is_some() && e.message.contains("File not found") {
                    return super::before::flash_redirect_with(
                        &call.ctx.app.cookie_key, call.ctx.clock.now().timestamp(), headers,
                        &format!("{}{ctx_path}/collaborations", call.origin), "error", "Collaboration file not found", true,
                    ).map_err(Fallback::after_write);
                }
                return Ok(api::committed_exception(e, None));
            }
        }
    }

    if html {
        return Ok(if old.is_some() {
            crate::redirect::found(&format!("{}{ctx_path}/collaborations", call.origin))
        } else {
            crate::redirect::found(&doc_url)
        });
    }
    let collab = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let member_ids: Vec<String> = gdb::collaborator_user_ids(pool, collab_id)
        .await?
        .into_iter()
        // After create the loaded association contains only invitees. The
        // author was inserted by the save callback on a separate instance.
        .filter(|uid| old.is_some() || *uid != author)
        .map(|o| o.map_or_else(String::new, |id| id.to_string()))
        .collect();
    let mut obj = collaboration_saved_json(&collab, &member_ids.join(","), data, can_create, can_delete);
    if old.is_some() {
        // Loaded ActiveRecord instances enumerate assigned columns first.
        let mut ordered = Map::new();
        ordered.insert("context_id".into(), json!(ctx_id));
        if item.is_some() {
            for key in ["title", "description", "user_id", "data", "url"] {
                ordered.insert(key.into(), obj[key].clone());
            }
            if selected.is_some() { ordered.insert("resource_link_lookup_uuid".into(), json!(lookup)); }
        }
        for key in ["title", "description", "url"] {
            if call.params.value(&format!("collaboration[{key}]")).is_some_and(|p| p.text().is_some() || matches!(p, api::Param::Null)) {
                ordered.insert(key.into(), obj[key].clone());
            }
        }
        for key in ["workflow_state", "context_code", "root_account_id"] {
            ordered.insert(key.into(), obj[key].clone());
        }
        if let Value::Object(columns) = obj {
            ordered.extend(columns);
        }
        obj = Value::Object(ordered);
    }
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
    if wants_json(&req) {
        return serve(app, req, Kind::Course, ctx, id, false).await;
    }
    super::collab_update::update_html(app, req, false, ctx, id).await
}

pub async fn group_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if wants_json(&req) {
        return serve(app, req, Kind::Group, ctx, id, false).await;
    }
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

pub(super) async fn serve(app: AppState, req: Request, kind: Kind, ctx: String, id: String, overridden: bool) -> Response {
    let html = !wants_json(&req);
    let direct_update = matches!(*req.method(), axum::http::Method::PUT | axum::http::Method::PATCH);
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| async move {
        let update = if overridden {
            let method = call.params.get("_method").map(str::to_ascii_lowercase);
            match method.as_deref() {
                Some("delete") => false,
                Some("put") | Some("patch") => true,
                _ => return Err(Fallback::method_override_or_no_route(method.as_deref())),
            }
        } else {
            direct_update
        };
        let me = viewer_id(&call);
        let pool = call.ctx.app.db.default_pool().clone();
        if html && me.is_none() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let res = edit_action(call, kind, ctx, id, lang, xhr, headers, path, update, html).await?;
        if html && res.status().is_server_error() {
            return Ok(res);
        }
        let res = if html || res.status().is_success() { crate::routes::auth::login_redirect::cache_buster(xhr, res) } else { res };
        with_user_id(res, &pool, me).await
    })
    .await
}

async fn collaboration_rights(
    call: &Call,
    kind: Kind,
    raw_ctx: &str,
    ctx_id: i64,
    me: i64,
) -> Result<(bool, bool, bool), Fallback> {
    let (ctx_delete, ctx_create, ctx_edit) = match kind {
        Kind::Course => {
            let course = find_course(call, raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            let ctx = ContextObj::Course(course);
            let mut perm = Perm::load(call, &ctx.scope(Some(me))).await?;
            perm.ask(|p| {
                (
                    ctx.grants(p, Some(UserId(me)), "manage_course_content_delete"),
                    ctx.grants(p, Some(UserId(me)), "create_collaborations"),
                    ctx.grants(p, Some(UserId(me)), "manage_course_content_edit"),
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
            let mut perm = Perm::load(call, &scope).await?;
            perm.ask(|p| {
                let pg = &p.facts.group_facts.groups[&ctx_id];
                (
                    p.grants(pg, Some(UserId(me)), "manage_course_content_delete"),
                    p.grants(pg, Some(UserId(me)), "create_collaborations"),
                    p.grants(pg, Some(UserId(me)), "manage_course_content_edit"),
                )
            })
            .await?
        }
    };
    Ok((ctx_delete, ctx_create, ctx_edit))
}

async fn edit_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    xhr: bool,
    headers: axum::http::HeaderMap,
    path: String,
    update: bool,
    html: bool,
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
        if html {
            return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return crate::routes::modules::web_unauthorized(&call, true);
    }

    let Some(collab) = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id).await? else {
        if !xhr {
            return Err(Fallback::not_found_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return Ok(web_error(axum::http::StatusCode::NOT_FOUND));
    };

    let (ctx_delete, ctx_create, ctx_edit) = collaboration_rights(&call, kind, &raw_ctx, ctx_id, me).await?;
    let is_author = collab.user_id == Some(me);
    let can_delete = ctx_delete || (is_author && ctx_create);
    if update {
        if !(ctx_edit || (is_author && ctx_create)) {
            return Ok(unauthorized(&call));
        }
        return save_document(&call, kind, ctx_id, collab.root_account_id, me, Some(&collab),
                             ctx_create, can_delete, false, &headers).await;
    }
    if !can_delete {
        if html {
            return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return Ok(unauthorized(&call));
    }

    if collab.kind.as_deref() == Some("GoogleDocsCollaboration")
        && crate::routes::submissions::value_to_boolean(call.params.get("delete_doc"))
    {
        if let (Some(doc), Some(id)) = (&collab.document_id, collab.user_id) {
            let Some((Some(token), Some(_))) = canvas_db::google_drive_rows::google_drive_tokens(pool, id).await? else {
                let error = missing_drive_token(ctx_type, ctx_id);
                return Err(Fallback::raised(error.class, error.message));
            };
            let drive = Drive::connect(&call, &token).await.map_err(|e| Fallback::raised(e.class, e.message))?;
            drive.delete(doc).await.map_err(|e| Fallback::raised(e.class, e.message))?;
        }
    }
    let author = match collab.user_id {
        Some(id) if !gdb::collaboration_has_author_row(pool, collab.id, id).await? => {
            Some((id, gdb::user_gmail(pool, id).await?))
        }
        _ => None,
    };
    let uuid = collab.uuid.clone().unwrap_or_else(super::conf_writes::securish_uuid);
    let data = data_json(collab.data.as_deref())?;
    let now = call.ctx.clock.now_naive();
    gdb::soft_delete_collaboration(pool, collab.id, ctx_type, ctx_id, now, &uuid, author).await?;

    if html {
        // destroy calls the nonexistent collaborations_url after deletion.
        crate::after_write::note_context(ctx_type, ctx_id);
        crate::after_write::note_error_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations")));
        let error = crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'collaborations_url' for an instance of CollaborationsController".into(),
        };
        return Ok(api::committed_exception(error, Some(axum::http::Method::DELETE)));
    }
    let mut after = collab;
    after.uuid = Some(uuid);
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
fn collaboration_saved_json(c: &CollaborationFullRow, collaborator_ids: &str, data: Value, create: bool, delete: bool) -> Value {
    let t = |v: Option<chrono::NaiveDateTime>| canvas_serializers::time(v);
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("collaboration_type".into(), json!(c.collaboration_type));
    m.insert("document_id".into(), json!(c.document_id));
    m.insert("user_id".into(), json!(c.user_id));
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("url".into(), json!(c.url));
    m.insert("data".into(), data);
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
        json!({ "read": true, "create": create, "update": true, "delete": delete }),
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

/// `rescue_action_in_public` for a non-API XHR request.
fn web_error(status: axum::http::StatusCode) -> Response {
    use axum::http::{HeaderValue, header};
    use axum::response::IntoResponse;
    let label = if status == axum::http::StatusCode::UNPROCESSABLE_ENTITY {
        "422 Unprocessable Content".to_string()
    } else {
        status.to_string()
    };
    let body = json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": label });
    let mut res = (status, body.to_string()).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// `CollaborationsController#show` for a course. Ported: a Google Docs collaboration the
/// viewer may read but has no `google_drive` user service for, which redirects to the
/// OAuth flow. Opening a document (`authorize_user`, LTI launches) stays with Rails.
pub async fn show(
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
    let (kind, ctx_type, ctx_id, account_id) = if path.starts_with("/groups/") {
        let group = find_group(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
        (Kind::Group, "Group", group.id, group.account_id)
    } else {
        let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
        (Kind::Course, "Course", course.id, course.account_id)
    };
    let context_path = format!("/{}s/{ctx_id}", ctx_type.to_ascii_lowercase());
    let at = ErrorAt::new(ctx_type, ctx_id, Some("collaborations"));
    if !check_collaborations_configured(&call, ctx_type, ctx_id, account_id).await? {
        return super::before::collaborations_not_configured(&call, &context_path).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        return Err(Fallback::unauthorized_at(at));
    }
    let Some(collab) = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id).await? else {
        return Err(Fallback::not_found_at(at));
    };
    let (delete, _, edit) = collaboration_rights(&call, kind, &raw_ctx, ctx_id, me).await?;
    let can_read = collab.user_id == Some(me)
        || edit
        || delete
        || gdb::user_is_collaborator(pool, collab.id, me).await?;
    if !can_read {
        return Err(Fallback::unauthorized_at(at));
    }
    // `GoogleDrive::MasqueradingException` (captured at :warn, so no ErrorReport)
    if masquerading {
        // write-safety: this branch returns
        gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
        return masquerade_flash_redirect(&call, &headers, &context_path);
    }
    // `valid_user?`: Google Docs needs the viewer's google_drive service
    let google = collab.kind.as_deref() == Some("GoogleDocsCollaboration");
    if !google || (collab.user_id.is_some() && gdb::user_has_any_google_drive_service(pool, me).await?) {
            let membership = match kind {
                Kind::Course => gdb::user_course_membership_type(pool, ctx_id, me).await?,
                Kind::Group if gdb::user_has_group_membership(pool, ctx_id, me).await? => Some("GroupMembership".to_string()),
                Kind::Group => None,
            };
            let mut target = collab.url.as_deref().map(|url| crate::redirect::location(&call.origin, url));
            let external = collab.kind.as_deref() == Some("ExternalToolCollaboration");
            let tool = if external {
                let controls = crate::routes::lti::Env::new(&call).await?.account_flag(collab.root_account_id, "lti_registrations_next").await?;
                content_item::tool(pool, ctx_type, ctx_id, controls, collab.url.as_deref().unwrap_or_default(), None).await?
            } else { None };
            gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
            if google {
                super::drive::authorize(&call, &collab, me).await.map_err(Fallback::after_write)?;
            }
            canvas_db::discussions_store::log_asset_participate(
                pool, me, ctx_type, ctx_id, collab.root_account_id, &format!("collaboration_{}", collab.id),
                "collaborations", "other", Some(&collab.title), membership.as_deref(), call.ctx.clock.now_naive(),
            ).await.map_err(Fallback::after_write)?;
            if external {
                let Some(tool) = tool else { return Err(Fallback::after_write(Fallback::nil_method("use_1_3?"))) };
                let mut lookup = collab.resource_link_lookup_uuid;
                if tool.lti_version == "1.3" && tool.developer_key_id.is_some() && lookup.is_none() {
                    let uuid = content_item::link(&call, ctx_type, ctx_id, collab.root_account_id, tool.id, collab.url.as_deref(), None, None)
                        .await.map_err(Fallback::after_write)?;
                    gdb::migrate_collaboration(pool, collab.id, &uuid, call.ctx.clock.now_naive()).await?;
                    lookup = Some(uuid);
                }
                let mut query = form_urlencoded::Serializer::new(String::new());
                query.append_pair("display", "borderless");
                if tool.lti_version == "1.3" && let Some(uuid) = lookup {
                    query.append_pair("resource_link_lookup_id", &uuid);
                }
                if let Some(url) = collab.url { query.append_pair("url", &url); }
                target = Some(format!("{}{context_path}/external_tools/retrieve?{}", call.origin, query.finish()));
            }
            let Some(location) = target else {
                let error = crate::after_write::RubyError {
                    class: "ActionController::ActionControllerError",
                    message: "Cannot redirect to nil!".into(),
                };
                return Err(Fallback::after_write(error));
            };
            return Ok(crate::redirect::found(&location));
    }
    gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
    let return_to: String =
        form_urlencoded::byte_serialize(format!("{}{path_and_query}", call.origin).as_bytes()).collect();
    let location = format!("{}/oauth?return_to={return_to}&service=google_drive", call.origin);
    Ok(crate::redirect::found(&location))
}

/// `flash[:error]` and a redirect to the course's collaborations list.
fn masquerade_flash_redirect(call: &Call, headers: &axum::http::HeaderMap, context_path: &str) -> Outcome {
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
    let mut res = crate::redirect::found(&format!("{}{context_path}/collaborations", call.origin));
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
