//! `MediaObjectsController` routes: `index`, `create_media_object`,
//! `update_media_object`, `show` (by `media_object_id`), `iframe_media_player`
//! (by `media_object_id` and bare), `media_object_inline`, `media_object_redirect`,
//! `media_object_thumbnail`, and `immersive_view`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store as fdb;
use canvas_db::media_objects_rows::{self as mdb, MediaObjectRow, MediaTrackRow, NewContextMediaObject};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{FilePerm, check_attachment_access, parse_numeric_id, viewer_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Encoding, Fallback, Page as ApiPage, Param};
use crate::page::{self, Page, Req, Shell};
use crate::rescue::{Action, Raised, RequestFacts};
use crate::routes::auth::crypto::canvas_slug;
use crate::routes::courses::{Perm, accept_language, unauthorized};
use crate::routes::groups_collab::{ContextObj, find_course, find_group};

// ---------------------------------------------------------------------------
// Helpers shared with `media_tracks.rs`
// ---------------------------------------------------------------------------

pub(super) fn wants_json(req: &Request) -> bool {
    let p = req.uri().path();
    p.ends_with(".json")
        || p.starts_with("/api/")
        || req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
}

pub(super) fn has_special_media_param(params: &api::Params) -> bool {
    ["verifier", "sf_verifier", "access_token", "instfs_id", "location"]
        .iter()
        .any(|p| params.has(p))
}

pub(super) fn params_str_list(params: &api::Params, key: &str) -> Vec<String> {
    match params.value(key) {
        Some(Param::List(items)) => items.iter().filter_map(|p| p.text().map(str::to_string)).collect(),
        Some(p) => p.text().map(|s| vec![s.to_string()]).unwrap_or_default(),
        None => vec![],
    }
}

pub(super) fn guaranteed_title(mo: &MediaObjectRow) -> String {
    if let Some(t) = mo.user_entered_title.as_deref().filter(|s| !s.is_empty()) {
        return t.to_string();
    }
    if let Some(t) = mo.title.as_deref().filter(|s| !s.is_empty()) {
        return t.to_string();
    }
    "Untitled".to_string()
}

pub(super) fn media_object_data_status(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let docs = yaml_rust2::YamlLoader::load_from_str(raw).ok()?;
    let yaml_rust2::Yaml::Hash(h) = docs.first()? else { return None };
    for (k, v) in h {
        if let yaml_rust2::Yaml::String(ks) = k {
            if ks.trim_start_matches(':') == "status" {
                if let yaml_rust2::Yaml::String(vs) = v {
                    if !vs.is_empty() {
                        return Some(vs.clone());
                    }
                }
            }
        }
    }
    None
}

pub(super) fn viewer_restrictions_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!({}))
}

pub(super) fn truncate_text(s: &str, max_len: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_len {
        return s.to_string();
    }
    if max_len <= 3 {
        return chars.into_iter().take(max_len).collect();
    }
    let mut out: String = chars.into_iter().take(max_len - 3).collect();
    out.push_str("...");
    out
}

/// `MediaObject#grants_right?(user, :add_captions | :delete_captions)`.
pub(super) async fn media_object_grants_captions(
    call: &Call,
    mo: &MediaObjectRow,
    right: &str,
) -> Result<bool, Fallback> {
    let Some(me) = viewer_id(call) else { return Ok(false) };
    let pool = call.ctx.app.db.default_pool();
    if let Some(att_id) = mo.attachment_id {
        if let Some(att) = fdb::attachment_by_id(pool, att_id).await? {
            let now = call.ctx.clock.now_naive();
            let domain_root = AccountId(call.ctx.domain_root_account.id);
            let mut perm = FilePerm::load(call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
            return check_attachment_access(pool, &mut perm, &att, Some(me), None, None, "update", domain_root, now).await;
        }
    }
    if mo.user_id == Some(me) {
        return Ok(true);
    }
    let ctx_right = if right == "delete_captions" {
        "manage_course_content_delete"
    } else {
        "manage_course_content_add"
    };
    match (mo.context_type.as_deref(), mo.context_id) {
        (Some("Course"), Some(cid)) => {
            if let Ok(course) = find_course(call, &cid.to_string()).await? {
                let ctx = ContextObj::Course(course);
                let mut perm = Perm::load(call, &ctx.scope(Some(me))).await?;
                return Ok(perm.ask(|p| ctx.grants(p, Some(UserId(me)), ctx_right)).await?);
            }
        }
        (Some("Group"), Some(gid)) => {
            if let Ok(group) = find_group(call, &gid.to_string()).await? {
                let scope = canvas_policy::enrollment_facts::GroupScope {
                    users: vec![UserId(me)],
                    groups: vec![group.id],
                    ..Default::default()
                };
                let mut perm = Perm::load(call, &scope).await?;
                return Ok(perm
                    .ask(|p| {
                        let pg = &p.facts.group_facts.groups[&group.id];
                        p.grants(pg, Some(UserId(me)), ctx_right)
                    })
                    .await?);
            }
        }
        _ => {}
    }
    Ok(false)
}

/// `CanvasKaltura::ClientV3.config`: an enabled `kaltura` plugin setting
/// whose settings have a `partner_id` and a `subpartner_id`.
pub(super) async fn kaltura_configured(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    Ok(kaltura_config(pool).await?.is_some())
}

/// [`kaltura_configured`]'s settings, `with_indifferent_access`.
pub(super) struct KalturaConfig(Vec<(String, canvas_core::yaml::Value)>);

impl KalturaConfig {
    /// `"#{config[key]}"`: `to_s` of a string or a number, `""` for nil.
    fn interp(&self, key: &str) -> Result<String, Fallback> {
        use canvas_core::yaml::Value;
        Ok(match self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
            None | Some(Value::Nil) => String::new(),
            Some(Value::Str(s)) => s.clone(),
            Some(Value::Int(i)) => i.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(_) => return Err(Fallback("Kaltura setting of another type")),
        })
    }
}

pub(super) async fn kaltura_config(pool: &canvas_db::PgPool) -> Result<Option<KalturaConfig>, Fallback> {
    use canvas_core::yaml::Value;
    let Some(raw) = canvas_db::graphql_w12_inbox::kaltura_plugin_settings(pool).await? else {
        return Ok(None);
    };
    let Value::Hash(pairs) = crate::api::raised::yaml(&raw)? else {
        return Ok(None);
    };
    let mut out = Vec::new();
    for (k, v) in pairs {
        if let Value::Str(k) | Value::Symbol(k) = k {
            out.push((k, v));
        }
    }
    let has = |k: &str| out.iter().any(|(pk, pv)| pk == k && !matches!(pv, Value::Nil | Value::Bool(false)));
    Ok((has("partner_id") && has("subpartner_id")).then_some(KalturaConfig(out)))
}

/// A call through `CanvasKaltura::ClientV3` (`MediaObject#media_sources`,
/// a caption asset): with Kaltura
/// configured, a call to Kaltura; without, `CanvasKaltura::ClientV3.new`
/// reads `config["domain"]` off a nil config. An action that already wrote
/// maps this with [`Fallback::after_write`], which keeps the noted error.
pub(super) async fn media_sources_error(pool: &canvas_db::PgPool) -> Fallback {
    match kaltura_configured(pool).await {
        Ok(true) => Fallback("Kaltura API call"),
        Ok(false) => Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()),
        Err(f) => f,
    }
}

/// `Api::V1::MediaObject#media_object_api_json`.
/// When `"sources"` is NOT excluded and Kaltura is configured (or missing),
/// callers must check Kaltura first.
pub(super) async fn media_object_api_json(
    call: &Call,
    mo: &MediaObjectRow,
    exclude: &[String],
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let exclude_sources = exclude.iter().any(|s| s == "sources");
    let exclude_tracks = exclude.iter().any(|s| s == "tracks");
    if !exclude_sources {
        return Err(media_sources_error(pool).await);
    }
    let can_add = media_object_grants_captions(call, mo, "add_captions").await?;
    let mut m = Map::new();
    m.insert("media_id".into(), json!(mo.media_id));
    m.insert("created_at".into(), canvas_serializers::time(Some(mo.created_at)));
    m.insert("media_type".into(), json!(mo.media_type));
    m.insert("title".into(), json!(guaranteed_title(mo)));
    m.insert("can_add_captions".into(), json!(can_add));
    m.insert("embedded_iframe_url".into(), json!(format!("{}/media_objects_iframe/{}", call.origin, mo.media_id)));
    m.insert("auto_caption_status".into(), json!(mo.auto_caption_status));
    if let Some(st) = media_object_data_status(mo.data.as_deref()) {
        m.insert("status".into(), json!(st));
    }
    m.insert("viewer_restrictions".into(), viewer_restrictions_value(&mo.viewer_restrictions_json));
    if !exclude_tracks {
        let tracks = mdb::media_tracks_for_object_all(pool, mo.id).await?;
        let arr: Vec<Value> = tracks
            .iter()
            .map(|t| media_object_embedded_track_json(&call.origin, &mo.media_id, t))
            .collect();
        m.insert("media_tracks".into(), Value::Array(arr));
    }
    Ok(Value::Object(m))
}

fn media_object_embedded_track_json(origin: &str, media_id: &str, t: &MediaTrackRow) -> Value {
    let asr = t.kind.as_deref() == Some("subtitles") && t.external_id.as_deref().is_some_and(|s| !s.is_empty());
    let mut m = Map::new();
    m.insert("kind".into(), json!(t.kind));
    m.insert("created_at".into(), canvas_serializers::time(Some(t.created_at)));
    m.insert("updated_at".into(), canvas_serializers::time(Some(t.updated_at)));
    m.insert("id".into(), json!(t.id));
    m.insert("locale".into(), json!(t.locale));
    m.insert("workflow_state".into(), json!(t.workflow_state));
    m.insert("asr".into(), json!(asr));
    m.insert("url".into(), json!(format!("{origin}/media_objects/{media_id}/media_tracks/{}", t.id)));
    Value::Object(m)
}

pub(super) async fn check_attachment_media_perm(
    call: &Call,
    att_id: i64,
    access_type: &str,
) -> Result<Result<(fdb::AttachmentRow, Option<MediaObjectRow>), Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(att) = fdb::attachment_by_id(pool, att_id).await? else {
        return Ok(Err(unauthorized(call)));
    };
    if att.file_state.as_deref() == Some("deleted") || att.workflow_state.as_deref() == Some("deleted") {
        return Ok(Err(unauthorized(call)));
    }
    let Some(ref media_entry_id) = att.media_entry_id else {
        return Ok(Err(unauthorized(call)));
    };
    let mo = mdb::find_media_object_by_media_id(pool, media_entry_id).await?;
    let viewer = viewer_id(call);
    let now = call.ctx.clock.now_naive();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    if access_type == "update"
        && crate::master_courses::is_editing_restricted(
            pool,
            att.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::Attachment,
            canvas_db::master_courses::EditType::Only(canvas_db::master_courses::LockType::Content),
        )
        .await?
    {
        return Ok(Err(unauthorized(call)));
    }
    let mut perm = FilePerm::load(call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    let allowed = check_attachment_access(pool, &mut perm, &att, viewer, None, None, access_type, domain_root, now).await?;
    if !allowed {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok((att, mo)))
}

// ===========================================================================
// 1. index (6 routes)
// ===========================================================================

#[derive(Clone, Copy)]
enum IndexScope {
    User,
    Course,
    Group,
}

pub(super) async fn user_index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, IndexScope::User, None, lang)).await
}

pub(super) async fn course_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, IndexScope::Course, Some(course_id), lang)).await
}

pub(super) async fn group_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, IndexScope::Group, Some(group_id), lang)).await
}

async fn index_action(
    call: Call,
    scope: IndexScope,
    raw_ctx: Option<String>,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let now = call.ctx.clock.now_naive();
    let domain_root = AccountId(call.ctx.domain_root_account.id);

    let (ctx_type, ctx_id, link_base) = match scope {
        IndexScope::User => ("User", me, format!("{}/api/v1/media_attachments", call.origin)),
        IndexScope::Course => {
            let course = match find_course(&call, raw_ctx.as_deref().unwrap_or("")).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            ("Course", course.id, format!("{}/api/v1/courses/{}/media_attachments", call.origin, course.id))
        }
        IndexScope::Group => {
            let group = match find_group(&call, raw_ctx.as_deref().unwrap_or("")).await? {
                Ok(g) => g,
                Err(res) => return Ok(res),
            };
            ("Group", group.id, format!("{}/api/v1/groups/{}/media_attachments", call.origin, group.id))
        }
    };

    let sort_created = call.params.get("sort") == Some("created_at");
    if let Some(s) = call.params.get("sort") {
        if !matches!(s, "title" | "created_at") {
            return Err(Fallback("media_objects index custom sort"));
        }
    }
    let desc = call.params.get("order") == Some("desc");
    let search = call.params.get("search_term");
    let exclude = params_str_list(&call.params, "exclude");

    // `Folder.root_folders` creates a missing root folder
    let mut wrote = false;
    let media_ids: Vec<String> = match scope {
        IndexScope::User => {
            let atts = mdb::list_context_media_attachments(pool, "User", me).await?;
            atts.into_iter().filter_map(|a| a.media_entry_id).collect()
        }
        IndexScope::Course | IndexScope::Group => {
            let atts = mdb::list_context_media_attachments(pool, ctx_type, ctx_id).await?;
            // Kaltura's answer can't follow the root folder's creation
            if !atts.is_empty() && !exclude.iter().any(|s| s == "sources") && kaltura_configured(pool).await? {
                return Err(media_sources_error(pool).await);
            }
            let root_fid = match mdb::find_root_folder_id(pool, ctx_type, ctx_id).await? {
                Some(id) => id,
                None => {
                    let root_acc = match ctx_type {
                        "Course" => fdb::find_course(pool, ctx_id).await?.map_or(domain_root.0, |c| c.root_account_id),
                        _ => fdb::find_group(pool, ctx_id).await?.map_or(domain_root.0, |g| g.root_account_id),
                    };
                    wrote = true;
                    fdb::get_or_create_root_folder(pool, ctx_type, ctx_id, root_acc, now).await?.id
                }
            };
            let mut fperm = FilePerm::load(&call, FilesScope { folders: vec![root_fid], ..FilesScope::default() }).await?;
            let can_read = fperm
                .ask(|p| {
                    p.facts
                        .files
                        .folders
                        .get(&root_fid)
                        .is_some_and(|f| p.grants(f, Some(UserId(me)), "read_contents"))
                })
                .await?;
            if !can_read {
                return Ok(unauthorized(&call));
            }
            let mut ids = Vec::new();
            if !atts.is_empty() {
                let att_ids: Vec<i64> = atts.iter().map(|a| a.id).collect();
                let mut aperm = FilePerm::load(&call, FilesScope { attachments: att_ids, ..FilesScope::default() }).await?;
                for att in atts {
                    if check_attachment_access(pool, &mut aperm, &att, Some(me), None, None, "download", domain_root, now).await? {
                        if let Some(mid) = att.media_entry_id {
                            ids.push(mid);
                        }
                    }
                }
            }
            ids
        }
    };

    let all = mdb::list_media_objects_by_media_ids(pool, &media_ids, search, sort_created, desc).await?;
    let Some(page) = ApiPage::from_params(&call.params, all.len()) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "The specified resource does not exist." }] }),
        )));
    };
    let slice = page.slice(&all);

    let mut out = Vec::with_capacity(slice.len());
    for mo in slice {
        let json = media_object_api_json(&call, mo, &exclude).await;
        out.push(if wrote { json.map_err(Fallback::after_write)? } else { json? });
    }
    let link = page.link_header(&link_base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ===========================================================================
// 2. create_media_object (POST /api/v1/media_objects, /api/v1/media_attachments,
//    /media_objects, /media_attachments)
// ===========================================================================

pub(crate) async fn create_media_object(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, create_media_object_action).await
}

fn permitted_viewer_restrictions(params: &api::Params) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(Param::Hash(h)) = params.value("viewer_restrictions")
        && let Some(v) = h.get("show_rolling_transcript")
    {
        let b = match v {
            Param::Bool(b) => *b,
            Param::Str(s) => matches!(s.as_str(), "true" | "1" | "t" | "yes" | "on"),
            Param::Num(n) => n != "0",
            Param::Null => false,
            _ => true,
        };
        out.insert("show_rolling_transcript".into(), Value::Bool(b));
    }
    out
}

async fn create_media_object_action(call: Call) -> Result<Response, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Ok(unauthorized(&call));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(ctx_code) = call.params.get("context_code") else {
        return Ok(unauthorized(&call));
    };
    let (ctx_type, ctx_id, allowed) = if let Some(rest) = ctx_code.strip_prefix("user_") {
        let uid: i64 = rest.parse().map_err(|_| Fallback("media_objects create context_code"))?;
        ("User", uid, uid == me)
    } else if let Some(rest) = ctx_code.strip_prefix("course_") {
        let course = match find_course(&call, rest).await? {
            Ok(c) => c,
            Err(_) => return Ok(unauthorized(&call)),
        };
        let ctx = ContextObj::Course(course.clone());
        let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
        let can = perm.ask(|p| ctx.grants(p, Some(UserId(me)), "read")).await?;
        ("Course", course.id, can)
    } else if let Some(rest) = ctx_code.strip_prefix("group_") {
        let group = match find_group(&call, rest).await? {
            Ok(g) => g,
            Err(_) => return Ok(unauthorized(&call)),
        };
        let scope = canvas_policy::enrollment_facts::GroupScope {
            users: vec![UserId(me)],
            groups: vec![group.id],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let can = perm
            .ask(|p| {
                let pg = &p.facts.group_facts.groups[&group.id];
                p.grants(pg, Some(UserId(me)), "read")
            })
            .await?;
        ("Group", group.id, can)
    } else {
        return Err(Fallback("media_objects create other context_code"));
    };

    if !allowed {
        return Ok(unauthorized(&call));
    }

    let (Some(media_id), Some(media_type), Some(raw_title)) =
        (call.params.get("id"), call.params.get("type"), call.params.get("title"))
    else {
        return Err(Fallback("media_objects create missing id, type or title"));
    };
    if media_id.is_empty() || media_type.is_empty() || raw_title.trim().is_empty() {
        return Err(Fallback("media_objects create blank values"));
    }
    let title = truncate_text(raw_title, 255);
    let user_entered_title = call
        .params
        .get("user_entered_title")
        .filter(|s| !s.trim().is_empty())
        .map(|s| truncate_text(s, 255));

    // Fall back if an existing object already matches (update path) or has an existing attachment
    if mdb::find_or_check_existing_media_object(pool, media_id, media_type, ctx_type, ctx_id)
        .await?
        .is_some()
    {
        return Err(Fallback("media_objects create existing object"));
    }
    if canvas_db::media_services_rows::media_object_exists(pool, media_id).await? {
        return Err(Fallback("media_objects create duplicate media_id"));
    }

    let root_id = call.ctx.domain_root_account.id;
    let env = crate::routes::graphql::flag_env(&call).await?;
    let target = canvas_flags::Target::account(&env, root_id).await?;
    let rolling = env.feature_enabled(&target, "rce_asr_captioning_improvements").await?;
    let mut restrictions = Map::new();
    restrictions.insert("show_rolling_transcript".into(), Value::Bool(rolling));
    for (k, v) in permitted_viewer_restrictions(&call.params) {
        restrictions.insert(k, v);
    }
    let restrictions_val = Value::Object(restrictions);

    let now = call.ctx.clock.now_naive();
    let uuid = canvas_slug(None, 40);
    let (id, attachment_id) = mdb::create_context_media_object(
        pool,
        &NewContextMediaObject {
            user_id: me,
            context_type: ctx_type,
            context_id: ctx_id,
            root_account_id: root_id,
            media_id,
            media_type,
            title: &title,
            user_entered_title: user_entered_title.as_deref(),
            attachment_uuid: &uuid,
            viewer_restrictions: &restrictions_val.to_string(),
            now,
        },
    )
    .await?;

    // `after_create :retrieve_details_later`
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let shard = canvas_jobs::ruby::shard_id_from_default(default_shard_id);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("MediaObject", id, "retrieve_details_ensure_codecs")
            .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        max_attempts: 1,
        shard_id: shard,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if user_entered_title.is_some() {
        let title_job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("MediaObject", id, "update_title_on_kaltura")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let top = canvas_jobs::ruby::RubyOptions {
            shard_id: shard,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        canvas_jobs::ruby::enqueue(&mut conn, &title_job, &top, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let ts = crate::routes::auth::fmt_time(now);
    Ok(call.json(json!({
        "media_object": {
            "id": id,
            "user_id": me,
            "context_id": ctx_id,
            "context_type": ctx_type,
            "workflow_state": "active",
            "user_type": null,
            "title": title,
            "user_entered_title": user_entered_title,
            "media_id": media_id,
            "media_type": media_type,
            "duration": null,
            "max_size": null,
            "root_account_id": root_id,
            "data": {},
            "created_at": ts,
            "updated_at": ts,
            "attachment_id": attachment_id,
            "total_size": null,
            "old_media_id": null,
            "auto_caption_status": null,
            "auto_caption_media_id": null,
            "viewer_restrictions": restrictions_val,
            "uuid": uuid,
        },
        "embedded_iframe_url": format!("{}/media_attachments_iframe/{attachment_id}", call.origin),
    })))
}

// ===========================================================================
// 3. update_media_object (PUT /api/v1/media_objects/{id}, /api/v1/media_attachments/{id})
// ===========================================================================

pub(super) async fn update_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, Some(media_object_id), None, lang)).await
}

pub(super) async fn update_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, None, Some(attachment_id), lang)).await
}

async fn update_action(
    call: Call,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    if has_special_media_param(&call.params) {
        return Err(Fallback("media_objects update special param"));
    }
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");

    let mut mo = if let Some(ref raw_att) = attachment_id {
        let att_id = parse_numeric_id(raw_att)?;
        let (_att, mo) = match check_attachment_media_perm(&call, att_id, "update").await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
        let Some(mo) = mo else {
            return Err(Fallback("update_media_object attachment without media_object"));
        };
        mo
    } else {
        let mid = media_object_id.as_deref().unwrap_or("");
        let Some(mo) = mdb::find_media_object_by_media_id(pool, mid).await? else {
            return Ok(unauthorized(&call));
        };
        if mo.user_id != Some(me) {
            return Ok(unauthorized(&call));
        }
        mo
    };

    let raw_title = call.params.get("user_entered_title").unwrap_or("");
    if raw_title.trim().is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "The user_entered_title parameter must have a value" }),
        )));
    }
    let new_title = truncate_text(raw_title, 255);
    let mut restrictions = match viewer_restrictions_value(&mo.viewer_restrictions_json) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    for (k, v) in permitted_viewer_restrictions(&call.params) {
        restrictions.insert(k, v);
    }
    let restrictions_json = Value::Object(restrictions).to_string();
    let now = call.ctx.clock.now_naive();
    mdb::update_media_object_title_and_restrictions(pool, mo.id, &new_title, &restrictions_json, now).await?;
    // `after_save :update_title_on_kaltura_later`
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("MediaObject", mo.id, "update_title_on_kaltura")
            .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;

    mo.user_entered_title = Some(new_title);
    mo.viewer_restrictions_json = restrictions_json;
    mo.updated_at = now;
    let body = media_object_api_json(&call, &mo, &["sources".to_string(), "tracks".to_string()]).await.map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(body))
}

// ===========================================================================
// 4. show (GET /media_objects/{media_object_id}/info)
// 5. iframe_media_player (GET /media_objects_iframe/{media_object_id} & /media_objects_iframe)
// ===========================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaViewKind {
    Info,
    Iframe,
    IframeBare,
}

pub(super) async fn media_object_info(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    serve_media_view(app, Some(media_object_id), req, MediaViewKind::Info).await
}

pub(super) async fn media_object_iframe(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    serve_media_view(app, Some(media_object_id), req, MediaViewKind::Iframe).await
}

pub(super) async fn media_object_iframe_bare(State(app): State<AppState>, req: Request) -> Response {
    serve_media_view(app, None, req, MediaViewKind::IframeBare).await
}

async fn serve_media_view(
    app: AppState,
    media_object_id: Option<String>,
    req: Request,
    kind: MediaViewKind,
) -> Response {
    let json_req = wants_json(&req)
        && (req.uri().path().ends_with(".json")
            || req
                .headers()
                .get("x-requested-with")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest")));
    let (parts, body) = req.into_parts();
    let facts = RequestFacts::new(&parts);
    let headers = parts.headers.clone();
    if json_req {
        return api::serve(app, Request::from_parts(parts, body), move |call| {
            media_view_json_action(call, facts, media_object_id, kind)
        })
        .await;
    }
    page::serve(app, Request::from_parts(parts, body), move |r| {
        media_view_action(r, facts, headers, media_object_id, kind)
    })
    .await
}

async fn media_view_json_action(
    call: Call,
    facts: RequestFacts,
    media_object_id: Option<String>,
    kind: MediaViewKind,
) -> Result<Response, Fallback> {
    if has_special_media_param(&call.params) {
        return Err(Fallback("media view special param"));
    }
    let pool = call.ctx.app.db.default_pool();
    let mid: Option<String> = media_object_id
        .or_else(|| call.params.get("media_object_id").map(str::to_string));
    let mo = match mid.as_deref() {
        Some(m) if !m.is_empty() => mdb::find_media_object_by_media_id(pool, m).await?,
        _ => None,
    };
    if mo.is_none() && !mid.as_deref().is_some_and(|m| !m.is_empty()) {
        return Ok(unauthorized(&call));
    }
    // Found or not, Rails reaches `CanvasKaltura::ClientV3.new` (via `media_sources`
    // or `MediaObject.create_if_id_exists`), which raises without a Kaltura config.
    if kaltura_configured(pool).await? {
        return Err(Fallback("media view with Kaltura configured"));
    }
    let mid_s = mid.as_deref().unwrap_or("").to_string();
    let act = Action {
        controller: "media_objects",
        action: if kind == MediaViewKind::Info { "show" } else { "iframe_media_player" },
        path_params: if mid.is_some() { &[("media_object_id", &mid_s)] } else { &[] },
        format_json: true,
        context: None,
    };
    let raised = Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
    crate::rescue::api_error(&call, &facts, &act, &raised).await
}

async fn media_view_action(
    req: Req,
    facts: RequestFacts,
    headers: HeaderMap,
    media_object_id: Option<String>,
    kind: MediaViewKind,
) -> Result<Response, Fallback> {
    if has_special_media_param(&req.params) {
        return Err(Fallback("media view special param"));
    }
    let pool = req.ctx.app.db.default_pool();
    let mid: Option<String> = media_object_id
        .or_else(|| req.params.get("media_object_id").map(str::to_string));
    let mo = match mid.as_deref() {
        Some(m) if !m.is_empty() => mdb::find_media_object_by_media_id(pool, m).await?,
        _ => None,
    };
    let has_mid = mid.as_deref().is_some_and(|m| !m.is_empty());
    if (mo.is_some() || has_mid) && kaltura_configured(pool).await? {
        return Err(Fallback("media view with Kaltura configured"));
    }
    if mo.is_none() && !has_mid {
        if req.ctx.login.is_none() {
            return Err(media_unauthorized());
        }
        let shell = Shell::load(&req).await?;
        let mut res = crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await?;
        let hd = res.headers_mut();
        hd.remove("content-security-policy");
        hd.remove("pragma");
        hd.insert("cache-control", HeaderValue::from_static("no-cache"));
        return Ok(res);
    }

    let shell = if req.ctx.login.is_none() { Shell::load_anonymous(&req).await? } else { Shell::load(&req).await? };
    let mut p = Page::default();
    if req.params.has("embedded") {
        p.body_classes.push("embedded");
    }
    // A media_id missing from the DB raises in the before_action, before the title is set.
    if let Some(mo) = mo.as_ref().filter(|_| kind != MediaViewKind::Info) {
        p.title = Some(format!("Video Player - {}", mo.title.as_deref().unwrap_or_default()));
    }
    let mid_s = mid.as_deref().unwrap_or("").to_string();
    let act = Action {
        controller: "media_objects",
        action: if kind == MediaViewKind::Info { "show" } else { "iframe_media_player" },
        path_params: if mid.is_some() { &[("media_object_id", &mid_s)] } else { &[] },
        format_json: false,
        context: None,
    };
    let raised = Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
    let mut res = crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await?;
    if kind != MediaViewKind::Info {
        res.headers_mut().remove("content-security-policy");
    }
    Ok(res)
}

// ===========================================================================
// 6. media_object_inline (GET /media_objects/{id})
// ===========================================================================

pub(super) async fn media_object_inline(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let json_req = wants_json(&req);
    let (parts, body) = req.into_parts();
    let facts = RequestFacts::new(&parts);
    let headers = parts.headers.clone();
    page::serve(app, Request::from_parts(parts, body), move |req| inline_action(req, id, facts, headers, json_req)).await
}

async fn inline_action(
    req: Req,
    id: String,
    facts: RequestFacts,
    headers: HeaderMap,
    json_req: bool,
) -> Result<Response, Fallback> {
    if has_special_media_param(&req.params) {
        return Err(Fallback("media_object_inline special param"));
    }
    let pool = req.ctx.app.db.default_pool();
    // `load_media_object` ONLY checks `params[:attachment_id]` or `params[:media_object_id]`,
    // NOT `params[:id]`!
    let mo = if let Some(att_raw) = req.params.get("attachment_id") {
        let att_id = parse_numeric_id(att_raw)?;
        let call = Call {
            origin: format!("{}://{}", req.scheme, req.host),
            ctx: req.ctx.clone(),
            params: req.params.clone(),
            enc: Encoding::default(),
        };
        match check_attachment_media_perm(&call, att_id, "download").await? {
            Ok((_, mo)) => mo,
            Err(res) => {
                if json_req {
                    return Ok(res);
                }
                if req.ctx.login.is_none() {
                    return Err(media_unauthorized());
                }
                let shell = Shell::load(&req).await?;
                return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
            }
        }
    } else if let Some(mid) = req.params.get("media_object_id") {
        mdb::find_media_object_by_media_id(pool, mid).await?
    } else {
        None
    };

    let Some(mo) = mo else {
        if json_req {
            let call = Call {
                origin: format!("{}://{}", req.scheme, req.host),
                ctx: req.ctx,
                params: req.params,
                enc: Encoding::default(),
            };
            return Ok(unauthorized(&call));
        }
        if req.ctx.login.is_none() {
            return Err(media_unauthorized());
        }
        let shell = Shell::load(&req).await?;
        let mut res = crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await?;
        let hd = res.headers_mut();
        hd.remove("content-security-policy");
        hd.remove("pragma");
        hd.insert("cache-control", HeaderValue::from_static("no-cache"));
        return Ok(res);
    };

    let shell = if req.ctx.login.is_none() { Shell::load_anonymous(&req).await? } else { Shell::load(&req).await? };
    let mut p = Page::default();
    p.env.insert("MEDIA_OBJECT_ID".into(), json!(id));
    p.env.insert("MEDIA_OBJECT_TYPE".into(), json!(mo.media_type.as_deref().unwrap_or("video")));
    // `MediaObjectsController#media_object_inline` calls `render` without a template under
    // `app/views/media_objects/` (the legacy template lives under `app/views/context/`),
    // raising `ActionView::MissingTemplate` -> 500 error page + ErrorReport.
    let act = Action {
        controller: "media_objects",
        action: "media_object_inline",
        path_params: &[("id", &id)],
        format_json: false,
        context: None,
    };
    let raised = Raised {
        class: "ActionView::MissingTemplate",
        message: "Missing template media_objects/media_object_inline, application/media_object_inline with {locale: [:en], formats: [:html], variants: [], handlers: [:raw, :erb, :html, :builder, :ruby, :prawn]}.",
    };
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await
}

// ===========================================================================
// 7. media_object_redirect (GET /media_objects/{id}/redirect & /media_attachments/{id}/redirect)
// ===========================================================================

pub(super) async fn redirect_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    serve_redirect(app, Some(media_object_id), None, req).await
}

pub(super) async fn redirect_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    serve_redirect(app, None, Some(attachment_id), req).await
}

async fn serve_redirect(
    app: AppState,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let json_req = wants_json(&req);
    api::serve(app, req, move |call| redirect_action(call, media_object_id, attachment_id, headers, json_req)).await
}

async fn redirect_action(
    call: Call,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    _headers: HeaderMap,
    json_req: bool,
) -> Result<Response, Fallback> {
    if has_special_media_param(&call.params) {
        return Err(Fallback("media_object_redirect special param"));
    }
    let pool = call.ctx.app.db.default_pool();
    if let Some(ref raw_att) = attachment_id {
        let att_id = parse_numeric_id(raw_att)?;
        if let Err(res) = check_attachment_media_perm(&call, att_id, "download").await? {
            if !json_req {
                return Err(media_unauthorized());
            }
            return Ok(res);
        }
    } else if let Some(ref mid) = media_object_id {
        if mdb::find_media_object_by_media_id(pool, mid).await?.is_none() {
            if !json_req {
                return Err(media_unauthorized());
            }
            return Ok(unauthorized(&call));
        }
    }
    let Some(config) = kaltura_config(pool).await? else {
        return Ok(plain_text_ok("Media Objects not configured"));
    };
    let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
    if perm.ask(|p| p.feature_enabled(p.site_admin(), "authenticated_iframe_content")).await? {
        // the media source's URL, fetched to follow its redirect
        return Err(media_sources_error(pool).await);
    }
    // `CanvasKaltura::ClientV3#assetSwfUrl(params[:id])`: the route has no `:id`
    let url = format!(
        "https://{}/kwidget/wid/_{}/uiconf_id/{}/entry_id/",
        config.interp("domain")?,
        config.interp("partner_id")?,
        config.interp("player_ui_conf")?,
    );
    Ok(crate::redirect::found(&url))
}

// ===========================================================================
// 8. media_object_thumbnail (GET /media_objects/{id}/thumbnail & /media_attachments/{id}/thumbnail)
// ===========================================================================

pub(super) async fn thumbnail_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    serve_thumbnail(app, Some(media_object_id), None, req).await
}

pub(super) async fn thumbnail_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    serve_thumbnail(app, None, Some(attachment_id), req).await
}

async fn serve_thumbnail(
    app: AppState,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    req: Request,
) -> Response {
    let json_req = wants_json(&req);
    api::serve(app, req, move |call| thumbnail_action(call, media_object_id, attachment_id, json_req)).await
}

async fn thumbnail_action(
    call: Call,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    json_req: bool,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `media_object_thumbnail` skips `check_media_permissions`, but still runs `load_media_object`
    // which returns `render_unauthorized_action` if `attachment_id` is missing/deleted/not a media attachment!
    if let Some(ref raw_att) = attachment_id {
        let att_id = parse_numeric_id(raw_att)?;
        let att = fdb::attachment_by_id(pool, att_id).await?;
        let valid = att.as_ref().is_some_and(|a| {
            a.file_state.as_deref() != Some("deleted")
                && a.workflow_state.as_deref() != Some("deleted")
                && a.media_entry_id.is_some()
        });
        if !valid {
            if !json_req {
                return Err(media_unauthorized());
            }
            return Ok(unauthorized(&call));
        }
    }
    let Some(config) = kaltura_config(pool).await? else {
        return Ok(plain_text_ok("Media Objects not configured"));
    };
    // `@media_object.try(:media_id) || @media_id`
    let entry = match (&attachment_id, &media_object_id) {
        (Some(raw_att), _) => {
            let att = fdb::attachment_by_id(pool, parse_numeric_id(raw_att)?).await?;
            let mid = att.and_then(|a| a.media_entry_id).unwrap_or_default();
            match mdb::find_media_object_by_media_id(pool, &mid).await? {
                Some(mo) => mo.media_id,
                // `@media_id` is the missing object's id: `nil.gsub`
                None => return Err(Fallback::nil_method("gsub")),
            }
        }
        (None, Some(mid)) => mdb::find_media_object_by_media_id(pool, mid).await?.map_or_else(|| mid.clone(), |mo| mo.media_id),
        (None, None) => return Err(Fallback::nil_method("gsub")),
    };
    let int = |k: &str| match call.params.value(k) {
        Some(p) => crate::api::raised::param_to_i(p).map_err(|e| Fallback::raised(e.class, e.message)),
        None => Ok(0),
    };
    let (width, height) = (int("width")?, int("height")?);
    // `(params[:type].presence || 2).to_i`
    let kind = match call.params.value("type") {
        Some(p) if !matches!(p, Param::Null) && !p.text().is_some_and(|t| t.trim().is_empty()) => {
            crate::api::raised::param_to_i(p).map_err(|e| Fallback::raised(e.class, e.message))?
        }
        _ => 2,
    };
    // `CanvasKaltura::ClientV3#thumbnail_url`
    let clean: String = entry.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let url = format!(
        "https://{}/p/{}/thumbnail/entry_id/{clean}/width/{width}/height/{height}/bgcolor/ffffff/type/{kind}/vid_sec/5",
        config.interp("resource_domain")?,
        config.interp("partner_id")?,
    );
    let mut res = crate::redirect::found(&url);
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    Ok(res)
}

fn plain_text_ok(body: &'static str) -> Response {
    let mut res = (StatusCode::OK, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

// ===========================================================================
// 9. immersive_view (GET /media_attachments/{attachment_id}/immersive_view)
// ===========================================================================

pub(super) async fn immersive_view(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let json_req = wants_json(&req);
    page::serve(app, req, move |req| immersive_view_action(req, attachment_id, headers, json_req)).await
}

async fn immersive_view_action(
    mut req: Req,
    raw_att: String,
    headers: HeaderMap,
    json_req: bool,
) -> Result<Response, Fallback> {
    if has_special_media_param(&req.params) {
        return Err(Fallback("immersive_view special param"));
    }
    let att_id = parse_numeric_id(&raw_att)?;
    let call = Call {
        origin: format!("{}://{}", req.scheme, req.host),
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: Encoding::default(),
    };
    let (_att, mo) = match check_attachment_media_perm(&call, att_id, "download").await? {
        Ok(v) => v,
        Err(res) => {
            if json_req {
                return Ok(res);
            }
            if req.ctx.login.is_none() {
                return Err(media_unauthorized());
            }
            req.ctx.localized = true;
            let shell = Shell::load(&req).await?;
            let mut r = crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await?;
            let hd = r.headers_mut();
            hd.remove("content-security-policy");
            hd.remove("pragma");
            hd.insert("cache-control", HeaderValue::from_static("no-cache"));
            return Ok(r);
        }
    };
    let env = crate::routes::graphql::flag_env(&call).await?;
    let target = canvas_flags::Target::account(&env, req.ctx.domain_root_account.id).await?;
    let flag_on = env.feature_enabled(&target, "rce_asr_captioning_improvements").await?;
    let rolling = mo
        .as_ref()
        .map(|m| viewer_restrictions_value(&m.viewer_restrictions_json))
        .and_then(|v| v.get("show_rolling_transcript").and_then(|b| b.as_bool()))
        .unwrap_or(false);
    if !(flag_on && rolling) {
        if json_req {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
            )));
        }
        if req.ctx.login.is_none() {
            return Err(Fallback("immersive_view 404 logged out"));
        }
        req.ctx.localized = true;
        let mut shell = Shell::load(&req).await?;
        // `not_found` raises `ActionController::RoutingError`, rescued outside
        // `around_action :set_locale`, so Rails renders it in English.
        shell.locale = "en".into();
        if shell.root_settings.get("help_link_name").is_none() {
            shell.help_link_name = "Help".into();
        }
        let l = shell.locale.as_str();
        let nf_title = crate::i18n::t(l, "shared.errors.404_message.title", "Page Not Found", &[]);
        let nf_h1 = crate::redirect::html_escape(&crate::i18n::t(l, "shared.errors.404_message.headings.page", "Page Not Found", &[]));
        let mut p = Page {
            title: Some(nf_title),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            skip_translation_preload: true,
            content: format!("<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>{nf_h1}</h1>\n</div>\n</div>"),
            ..Default::default()
        };
        p.env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
        let mut res = page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert("cache-control", HeaderValue::from_static("no-cache"));
        h.remove("pragma");
        return Ok(res);
    }
    // When enabled and rolling is true, `media_attachment_api_json` invokes Kaltura; fall back.
    Err(Fallback("immersive_view Kaltura media_attachment_api_json"))
}

/// `render_unauthorized_action` as HTML from a media controller's
/// `before_action`: no `@context` and no active tab, so the 401 page in the
/// plain layout (the login page with nobody logged in).
pub(super) fn media_unauthorized() -> Fallback {
    Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
        no_context: true,
        js_env_from_view: true,
        page_no_cache: true,
        ..Default::default()
    })
}
