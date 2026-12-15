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

/// `MediaObject#viewed!`: schedules `updated_viewed_at_and_retrieve_details`
/// unless the object was last viewed more than an hour ago. Returns whether
/// it wrote. `attachment_id` is `current_attachment`, which `load_media_object`
/// sets only for an attachment route.
// write-safety: the job only refreshes last_viewed_at and Kaltura details; a rerun's second copy changes nothing
pub(super) async fn viewed(
    pool: &canvas_db::PgPool,
    mo: &MediaObjectRow,
    attachment_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    use canvas_jobs::ruby::{self as rj, RubyValue};
    if let Some(raw) = &mo.data {
        let data = api::raised::yaml_json_utc(&api::raised::yaml(raw)?)?;
        if let Some(at) = data.get("last_viewed_at").filter(|v| !v.is_null() && v.as_bool() != Some(false)) {
            if let Some(at) = at.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
                if at.naive_utc() <= now - chrono::Duration::hours(1) {
                    return Ok(false);
                }
            } else {
                let class = match at {
                    Value::String(_) => "String",
                    Value::Number(n) if n.is_i64() => "Integer",
                    Value::Number(_) => "Float",
                    _ => return Err(Fallback::raised("NoMethodError", format!("undefined method '>' for {at}"))),
                };
                return Err(Fallback::raised("ArgumentError", format!("comparison of {class} with ActiveSupport::TimeWithZone failed")));
            }
        }
    }
    let current_attachment = attachment_id.map_or(RubyValue::Nil, |id| RubyValue::ActiveRecord { class: "Attachment".into(), id });
    let job = rj::RubyJob::PerformableMethod(
        rj::PerformableMethod::on_record("MediaObject", mo.id, "updated_viewed_at_and_retrieve_details")
            .args(vec![rj::naive_utc_to_time_with_zone(now), current_attachment])
            .sender(rj::Sender::SelfObject),
    );
    let opts = rj::RubyOptions {
        max_attempts: 1,
        shard_id: rj::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        ..rj::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    rj::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(true)
}

/// `after_action :cache_buster`: a page (not API, not XHR) request's
/// successful answer gets `set_no_cache_headers`.
pub(super) fn cache_buster(req: &Request) -> bool {
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    !xhr && !req.uri().path().starts_with("/api/")
}

/// Applies [`cache_buster`]'s answer to a successful (2xx) answer. A raise
/// or a halting filter skips after_actions; those answers set their own
/// headers, and so does an action's own redirect.
pub(super) fn bust_cache(mut res: Response, bust: bool) -> Response {
    if bust && res.status().is_success() && res.extensions().get::<crate::proxy::Proxied>().is_none() {
        super::w16_b2::apply_cache_buster(&mut res, false);
    }
    res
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
pub(crate) async fn media_object_grants_captions(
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
pub(crate) struct KalturaConfig(Vec<(String, canvas_core::yaml::Value)>);

impl KalturaConfig {
    /// `config[key]` as JSON (`nil` when missing).
    pub(crate) fn json(&self, key: &str) -> Result<serde_json::Value, Fallback> {
        match self.0.iter().find(|(k, _)| k == key) {
            None => Ok(serde_json::Value::Null),
            Some((_, v)) => crate::api::raised::yaml_json_utc(v),
        }
    }

    /// `config.slice(..)` keeps `key`.
    pub(crate) fn has_key(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    /// `config[key]` is present and not nil.
    pub(crate) fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, v)| k == key && !matches!(v, canvas_core::yaml::Value::Nil))
    }

    /// `"#{config[key]}"`: `to_s` of a string or a number, `""` for nil.
    pub(crate) fn interp(&self, key: &str) -> Result<String, Fallback> {
        use canvas_core::yaml::Value;
        Ok(match self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v) {
            None | Some(Value::Nil) => String::new(),
            Some(Value::Str(s)) => s.clone(),
            Some(Value::Int(i)) => i.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(v) => v.key_to_s().unwrap_or_else(|_| api::raised::ruby_inspect_yaml(v)),
        })
    }

    /// `CanvasKaltura::ClientV3#thumbnail_url` (`vid_sec` 5).
    pub(crate) fn thumbnail_url(&self, entry: &str, width: i128, height: i128, bgcolor: &str, kind: i128) -> Result<String, Fallback> {
        let clean: String = entry.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        let bgcolor: String = bgcolor.chars().filter(char::is_ascii_hexdigit).collect();
        Ok(format!(
            "https://{}/p/{}/thumbnail/entry_id/{clean}/width/{width}/height/{height}/bgcolor/{bgcolor}/type/{kind}/vid_sec/5",
            self.interp("resource_domain")?,
            self.interp("partner_id")?,
        ))
    }
}

pub(crate) async fn kaltura_config(pool: &canvas_db::PgPool) -> Result<Option<KalturaConfig>, Fallback> {
    use canvas_core::yaml::Value;
    let Some(raw) = canvas_db::graphql_w12_inbox::kaltura_plugin_settings(pool).await? else {
        return Ok(None);
    };
    let Value::Hash(pairs) = crate::api::raised::yaml(&raw)? else {
        return Ok(None);
    };
    // `res["partner_id"] && res["subpartner_id"]` reads string keys; the
    // result is then `with_indifferent_access`
    let has = |k: &str| {
        pairs.iter().any(|(pk, pv)| matches!(pk, Value::Str(s) if s == k) && !matches!(pv, Value::Nil | Value::Bool(false)))
    };
    if !(has("partner_id") && has("subpartner_id")) {
        return Ok(None);
    }
    let mut out = Vec::new();
    for (k, v) in pairs {
        if let Value::Str(k) | Value::Symbol(k) = k {
            out.push((k, v));
        }
    }
    Ok(Some(KalturaConfig(out)))
}

/// Where `media_sources_json` points each source under
/// `authenticated_iframe_content`.
pub(super) enum SourcesFor<'a> {
    Object,
    Attachment { id: i64, verifier: Option<&'a str>, access_token: Option<&'a str>, instfs_id: Option<&'a str>, location: Option<&'a str> },
}

/// `media_sources_json`: `MediaObject#media_sources` (`ClientV3#media_sources`),
/// each with `src` and a `label`. Without a Kaltura config `ClientV3.new`
/// raises on the nil config.
pub(super) async fn media_sources_json(call: &Call, media_id: Option<&str>, for_: SourcesFor<'_>) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(cfg) = kaltura_config(pool).await? else {
        return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()));
    };
    let mut client = super::kaltura::Client::new(&call.ctx, &cfg)?;
    let sources = client.media_sources(media_id).await?;
    let env = crate::routes::graphql::flag_env(call).await?;
    let authenticated = match env.site_admin_id {
        Some(sa) => {
            let target = canvas_flags::Target::account(&env, sa).await.map_err(api::raised::db_err)?;
            env.feature_enabled(&target, "authenticated_iframe_content").await.map_err(api::raised::db_err)?
        }
        None => false,
    };
    let mut out = Vec::new();
    for src in sources {
        let mut m = Map::new();
        for (k, v) in &src {
            m.insert(k.clone(), json!(v));
        }
        let bitrate = super::kaltura::get(&src, "bitrate").unwrap_or_default().to_string();
        if authenticated {
            // `url_for` drops nil params and sorts the query
            let mut q: Vec<(&str, &str)> = vec![("bitrate", bitrate.as_str())];
            let path = match &for_ {
                SourcesFor::Object => format!("/media_objects/{}/redirect", media_id.unwrap_or_default()),
                SourcesFor::Attachment { id, verifier, access_token, instfs_id, location } => {
                    for (k, v) in [("verifier", verifier), ("access_token", access_token), ("instfs_id", instfs_id), ("location", location)] {
                        if let Some(v) = v {
                            q.push((k, *v));
                        }
                    }
                    format!("/media_attachments/{id}/redirect")
                }
            };
            q.sort_by(|a, b| a.0.cmp(b.0));
            let query: Vec<String> = q
                .iter()
                .map(|(k, v)| format!("{k}={}", form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()))
                .collect();
            m.insert("url".into(), json!(format!("{}{path}?{}", call.origin, query.join("&"))));
        }
        let url = m.get("url").cloned().unwrap_or(Value::Null);
        m.insert("src".into(), url);
        m.insert("label".into(), json!(format!("{} kbps", crate::api::paginate::ruby_to_i(&bitrate).div_euclid(1024))));
        out.push(Value::Object(m));
    }
    Ok(Value::Array(out))
}

/// `Api::V1::MediaObject#media_attachment_api_json` (`mo` `None`:
/// `MediaObject.new`), with the media sources from Kaltura. `link_params`:
/// the caller passes `verifier:`, `access_token:`, `instfs_id:` and
/// `location:` from the request (the player and immersive view, not `show`).
pub(super) async fn media_attachment_api_json(
    call: &Call,
    att: &fdb::AttachmentRow,
    mo: Option<&MediaObjectRow>,
    can_update: bool,
    link_params: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let p = |k: &str| call.params.get(k).filter(|v| link_params && !v.is_empty());
    let (verifier, access_token, instfs_id, location) = (p("verifier"), p("access_token"), p("instfs_id"), p("location"));
    let sources = media_sources_json(
        call,
        mo.map(|m| m.media_id.as_str()),
        SourcesFor::Attachment { id: att.id, verifier, access_token, instfs_id, location },
    )
    .await?;
    let mut m = Map::new();
    m.insert("media_id".into(), json!(mo.map(|m| &m.media_id)));
    m.insert("created_at".into(), canvas_serializers::time(mo.map(|m| m.created_at)));
    m.insert("media_type".into(), json!(mo.and_then(|m| m.media_type.as_deref())));
    m.insert("title".into(), json!(mo.map_or_else(|| "Untitled".to_string(), guaranteed_title)));
    m.insert("can_add_captions".into(), json!(can_update));
    m.insert("media_sources".into(), sources);
    m.insert("embedded_iframe_url".into(), json!(format!("{}/media_attachments_iframe/{}", call.origin, att.id)));
    m.insert("auto_caption_status".into(), json!(mo.and_then(|m| m.auto_caption_status.as_deref())));
    if let Some(st) = mo.and_then(|m| media_object_data_status(m.data.as_deref())) {
        m.insert("status".into(), json!(st));
    }
    m.insert("viewer_restrictions".into(), mo.map_or_else(|| json!({}), |m| viewer_restrictions_value(&m.viewer_restrictions_json)));
    let tracks = mdb::media_tracks_include_originals(pool, att.id, mo.map(|m| m.id), mo.and_then(|m| m.attachment_id)).await?;
    // `show_media_attachment_tracks_url(..., access_token:, instfs_id:, location:)`
    let mut q: Vec<(&str, &str)> = [("access_token", access_token), ("instfs_id", instfs_id), ("location", location)]
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| (k, v)))
        .collect();
    q.sort_by(|a, b| a.0.cmp(b.0));
    let query = if q.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = q.iter().map(|(k, v)| format!("{k}={}", form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>())).collect();
        format!("?{}", parts.join("&"))
    };
    let arr: Vec<Value> = tracks
        .iter()
        .map(|t| {
            let asr = t.kind.as_deref() == Some("subtitles") && t.external_id.as_deref().is_some_and(|s| !s.is_empty());
            let mut j = Map::new();
            j.insert("kind".into(), json!(t.kind));
            j.insert("created_at".into(), canvas_serializers::time(Some(t.created_at)));
            j.insert("updated_at".into(), canvas_serializers::time(Some(t.updated_at)));
            j.insert("id".into(), json!(t.id));
            j.insert("locale".into(), json!(t.locale));
            j.insert("workflow_state".into(), json!(t.workflow_state));
            j.insert("inherited".into(), json!(t.inherited));
            j.insert("asr".into(), json!(asr));
            j.insert("url".into(), json!(format!("{}/media_attachments/{}/media_tracks/{}{query}", call.origin, att.id, t.id)));
            Value::Object(j)
        })
        .collect();
    m.insert("media_tracks".into(), Value::Array(arr));
    Ok(Value::Object(m))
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
    let can_add = media_object_grants_captions(call, mo, "add_captions").await?;
    let sources = if exclude_sources { None } else { Some(media_sources_json(call, Some(&mo.media_id), SourcesFor::Object).await?) };
    let mut m = Map::new();
    m.insert("media_id".into(), json!(mo.media_id));
    m.insert("created_at".into(), canvas_serializers::time(Some(mo.created_at)));
    m.insert("media_type".into(), json!(mo.media_type));
    m.insert("title".into(), json!(guaranteed_title(mo)));
    m.insert("can_add_captions".into(), json!(can_add));
    if let Some(sources) = sources {
        m.insert("media_sources".into(), sources);
    }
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
    let allowed = check_attachment_access(pool, &mut perm, &att, viewer, call.params.get("verifier"), call.params.get("location"), access_type, domain_root, now).await?;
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
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    api::serve(app, Request::from_parts(parts, body), move |call| index_action(call, IndexScope::User, None, lang, facts)).await
}

pub(super) async fn course_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    api::serve(app, Request::from_parts(parts, body), move |call| index_action(call, IndexScope::Course, Some(course_id), lang, facts)).await
}

pub(super) async fn group_index(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    api::serve(app, Request::from_parts(parts, body), move |call| index_action(call, IndexScope::Group, Some(group_id), lang, facts)).await
}

async fn index_action(
    call: Call,
    scope: IndexScope,
    raw_ctx: Option<String>,
    lang: Option<String>,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    // `index` finds its context into a local, never `get_context`'s `@context`
    call.ctx.skip_context_enrollment();
    crate::after_write::note_no_context();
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

    let sort = call.params.get("sort").unwrap_or("title");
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
                // render_unauthorized_action returns its rendered string, so
                // scope.order raises after the 403 has already been rendered.
                let key = if ctx_type == "Course" { "course_id" } else { "group_id" };
                let act = crate::rescue::Action {
                    controller: "media_objects", action: "index", format_json: true, context: None,
                    path_params: &[("format", api::error_report::NIL), (key, raw_ctx.as_deref().unwrap_or_default())],
                };
                let raised = crate::rescue::Raised {
                    class: "NoMethodError", message: "undefined method 'order' for an instance of String",
                };
                crate::rescue::log_only(&call.ctx, &facts, &act, &raised).await.map_err(Fallback::after_write)?;
                return Ok(unauthorized(&call));
            }
            let mut ids = Vec::new();
            if !atts.is_empty() {
                let att_ids: Vec<i64> = atts.iter().map(|a| a.id).collect();
                let mut aperm = FilePerm::load(&call, FilesScope { attachments: att_ids, ..FilesScope::default() }).await?;
                for att in atts {
                    if check_attachment_access(pool, &mut aperm, &att, Some(me), call.params.get("verifier"), call.params.get("location"), "download", domain_root, now).await? {
                        if let Some(mid) = att.media_entry_id {
                            ids.push(mid);
                        }
                    }
                }
            }
            ids
        }
    };

    // `order(sort => dir)` quotes an unknown key as a bare column, and
    // PostgreSQL's error then quotes Rails' own SQL text.
    if sort != "title" && !mdb::media_object_column(pool, sort).await? {
        let dir = if desc { "DESC" } else { "ASC" };
        let prefix = r#"SELECT "media_objects".* FROM "media_objects" WHERE ("media_objects"."media_id" = $1 OR "media_objects"."old_media_id" = $2 AND "media_objects"."old_media_id" IS NOT NULL) ORDER BY "#;
        let quoted = sort.replace('"', "\"\"");
        let sql = format!("{prefix}\"{quoted}\" {dir} LIMIT $3 OFFSET $4");
        let message = super::super::users::pg_error::libpq_message(
            "ERROR", &format!("column \"{sort}\" does not exist"), &sql, Some(prefix.len() + 1),
        );
        let error = crate::after_write::RubyError {
            class: "ActiveRecord::StatementInvalid",
            message: format!("PG::UndefinedColumn: {message} caused by {message}"),
        };
        return Err(if wrote { Fallback::after_write(error) } else { api::raised::before_write(error) });
    }
    let all = mdb::list_media_objects_by_media_ids(pool, &media_ids, search, sort, desc).await?;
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

    let no_context = || Fallback::nil_method("grants_any_right?");
    let ctx_code = call.params.get("context_code").ok_or_else(no_context)?;
    let (ctx_type, ctx_id, allowed) = if let Some(rest) = ctx_code.strip_prefix("user_") {
        let uid = api::find::find_id(rest)?.ok_or_else(no_context)?;
        if !canvas_db::submissions_rows::user_exists(pool, uid).await? {
            return Err(no_context());
        }
        let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
        let can = super::verifier::context_right(&mut perm, "user", uid, Some(UserId(me)), "read").await?;
        ("User", uid, can)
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
    } else if let Some(rest) = ctx_code.strip_prefix("account_") {
        let id = api::find::find_id(rest)?.ok_or_else(no_context)?;
        fdb::find_account(pool, id).await?.ok_or_else(no_context)?;
        let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
        let can = super::verifier::context_right(&mut perm, "account", id, Some(UserId(me)), "read").await?;
        ("Account", id, can)
    } else {
        return Err(no_context());
    };
    // `@context = Context.find_by_asset_string(...)`
    crate::after_write::note_context(ctx_type, ctx_id);

    if !allowed {
        return Ok(unauthorized(&call));
    }

    let (Some(media_id), Some(media_type)) = (call.params.get("id"), call.params.get("type")) else {
        return Err(Fallback::nil_method("attachment_id"));
    };
    if ctx_type == "Account" {
        return Err(Fallback::nil_method("attachment_id"));
    }
    if media_id.trim().is_empty() {
        return Ok(api::error::record_invalid(&call, &[("media_id", "can't be blank", "blank")]));
    }
    let title = call.params.get("title").map(|s| truncate_text(s, 255));
    let user_entered_title = call
        .params
        .get("user_entered_title")
        .filter(|s| !s.trim().is_empty())
        .map(|s| truncate_text(s, 255));

    let existing = mdb::find_or_check_existing_media_object(pool, media_id, media_type, ctx_type, ctx_id).await?;
    let duplicate = existing.as_ref().is_some_and(|m| m.attachment_id.is_none())
        || (existing.is_none() && canvas_db::media_services_rows::media_object_exists(pool, media_id).await?);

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
    let mut uuid = canvas_slug(None, 40);
    let mut data = json!({});
    if let Some(mo) = &existing {
        if let Some(raw) = &mo.data {
            data = api::raised::yaml_json_utc(&api::raised::yaml(raw)?)?;
        }
        if let Some(aid) = mo.attachment_id {
            uuid = fdb::attachment_by_id(pool, aid).await?.and_then(|a| a.uuid)
                .ok_or_else(|| Fallback::nil_method("uuid"))?;
        }
    }
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let shard = canvas_jobs::ruby::shard_id_from_default(default_shard_id);
    let restrictions_json = restrictions_val.to_string();
    let attrs = NewContextMediaObject {
        user_id: me,
        context_type: ctx_type,
        context_id: ctx_id,
        root_account_id: root_id,
        media_id,
        media_type,
        title: title.as_deref(),
        user_entered_title: user_entered_title.as_deref(),
        attachment_uuid: &uuid,
        viewer_restrictions: &restrictions_json,
        now,
    };
    // An existing attachment with the same entry id prevents create_attachment.
    // Rails still saves the object, then media_attachment_iframe_url(nil) raises.
    if duplicate {
        if let Some(mo) = &existing {
            mdb::save_context_media_object(pool, mo.id, &attrs).await.map_err(Fallback::after_write)?;
        } else {
            let mut conn = pool.acquire().await?;
            let id = mdb::insert_media_object(&mut conn, &attrs, None).await.map_err(Fallback::after_write)?;
            enqueue_details(&mut conn, id, shard, now, None).await.map_err(Fallback::after_write)?;
        }
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "ActionController::UrlGenerationError",
            message: r#"No route matches {action: "iframe_media_player", attachment_id: nil, controller: "media_objects"}, missing required keys: [:attachment_id]"#.into(),
        }));
    }
    let (id, attachment_id, updated_at) = if let Some(mo) = &existing {
        let saved = mdb::save_context_media_object(pool, mo.id, &attrs).await?;
        (mo.id, mo.attachment_id.expect("checked above"), saved.unwrap_or(mo.updated_at))
    } else {
        let (id, attachment_id) = mdb::create_context_media_object(pool, &attrs).await?;
        // the attachment's `touch_context`
        fdb::touch_context(pool, ctx_type, ctx_id, now).await.map_err(Fallback::after_write)?;
        // Only after_create schedules retrieve_details_later.
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        enqueue_details(&mut conn, id, shard, now, None).await.map_err(Fallback::after_write)?;
        (id, attachment_id, now)
    };
    if user_entered_title.is_some() {
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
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

    let old = existing.as_ref();
    let title = title.as_deref().or_else(|| old?.title.as_deref());
    let user_entered_title = user_entered_title.as_deref().or_else(|| old?.user_entered_title.as_deref());
    Ok(call.json(json!({
        "media_object": {
            "id": id,
            "user_id": me,
            "context_id": ctx_id,
            "context_type": ctx_type,
            "workflow_state": old.map_or("active", |m| m.workflow_state.as_str()),
            "user_type": old.and_then(|m| m.user_type.as_deref()),
            "title": title,
            "user_entered_title": user_entered_title,
            "media_id": media_id,
            "media_type": media_type,
            "duration": old.and_then(|m| m.duration),
            "max_size": old.and_then(|m| m.max_size),
            "root_account_id": root_id,
            "data": data,
            "created_at": crate::routes::auth::fmt_time(old.map_or(now, |m| m.created_at)),
            "updated_at": crate::routes::auth::fmt_time(updated_at),
            "attachment_id": attachment_id,
            "total_size": old.and_then(|m| m.total_size),
            "old_media_id": old.and_then(|m| m.old_media_id.as_deref()),
            "auto_caption_status": old.and_then(|m| m.auto_caption_status.as_deref()),
            "auto_caption_media_id": old.and_then(|m| m.auto_caption_media_id.as_deref()),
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
            return Err(Fallback::nil_method("user_entered_title="));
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

async fn enqueue_details(
    conn: &mut canvas_db::PgConnection,
    id: i64,
    shard_id: Option<i64>,
    now: chrono::NaiveDateTime,
    entry: Option<&str>,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby as rj;
    let (method, sender) = match entry {
        Some(_) => ("retrieve_details", rj::Sender::Other),
        None => ("retrieve_details_ensure_codecs", rj::Sender::SelfObject),
    };
    let job = rj::RubyJob::PerformableMethod(rj::PerformableMethod::on_record("MediaObject", id, method).sender(sender));
    let opts = rj::RubyOptions {
        shard_id,
        singleton: entry.map(|mid| format!("retrieve_media_details:{mid}")),
        ..Default::default()
    };
    rj::enqueue(conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

async fn discover(ctx: &crate::ctx::Ctx, cfg: &KalturaConfig, mid: &str) -> Result<MediaObjectRow, Fallback> {
    use super::kaltura::{Client, SessionType, get};
    let mut client = Client::new(ctx, cfg)?;
    client.start_session(SessionType::Admin, None).await?;
    let pool = ctx.app.db.default_pool();
    if client.media_get(mid).await?.as_ref().and_then(|info| get(info, "id")).is_none()
        || mdb::find_media_object_by_media_id(pool, mid).await?.is_some()
    {
        return Err(Fallback::not_found_at(Default::default()));
    }
    let now = ctx.clock.now_naive();
    let shard = canvas_jobs::ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let mo = mdb::create_discovered_media_object(pool, mid, now).await.map_err(Fallback::after_write)?;
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    enqueue_details(&mut conn, mo.id, shard, now, None).await.map_err(Fallback::after_write)?;
    enqueue_details(&mut conn, mo.id, shard, now, Some(mid)).await.map_err(Fallback::after_write)?;
    Ok(mo)
}

async fn media_view_json_action(
    call: Call,
    facts: RequestFacts,
    media_object_id: Option<String>,
    kind: MediaViewKind,
) -> Result<Response, Fallback> {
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
    if let Some(cfg) = kaltura_config(pool).await? {
        let mo = match mo {
            Some(mo) => mo,
            None => discover(&call.ctx, &cfg, mid.as_deref().unwrap_or_default()).await?,
        };
        let wrote = viewed(pool, &mo, None, call.ctx.clock.now_naive()).await?;
        let body = media_object_api_json(&call, &mo, &[]).await;
        let body = if wrote { body.map_err(|f| if f.0 == Fallback::RAISED.0 { f } else { Fallback::after_write(f.0) })? } else { body? };
        if kind != MediaViewKind::Info {
            return Ok(axum::response::Html("<div id='player_container'>Loading...</div>").into_response());
        }
        return Ok(call.json(body));
    }
    // `load_media_object_from_service`'s `viewed!`, before the permission check
    let wrote = match &mo {
        Some(m) => viewed(pool, m, None, call.ctx.clock.now_naive()).await?,
        None => false,
    };
    let mid_s = mid.as_deref().unwrap_or("").to_string();
    let act = Action {
        controller: "media_objects",
        action: if kind == MediaViewKind::Info { "show" } else { "iframe_media_player" },
        path_params: if mid.is_some() { &[("media_object_id", &mid_s)] } else { &[] },
        format_json: true,
        context: None,
    };
    let raised = Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
    let res = crate::rescue::api_error(&call, &facts, &act, &raised).await;
    if wrote { res.map_err(|f| Fallback::after_write(f.0)) } else { res }
}

async fn media_view_action(
    req: Req,
    facts: RequestFacts,
    headers: HeaderMap,
    media_object_id: Option<String>,
    kind: MediaViewKind,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let mid: Option<String> = media_object_id
        .or_else(|| req.params.get("media_object_id").map(str::to_string));
    let mo = match mid.as_deref() {
        Some(m) if !m.is_empty() => mdb::find_media_object_by_media_id(pool, m).await?,
        _ => None,
    };
    let has_mid = mid.as_deref().is_some_and(|m| !m.is_empty());
    if (mo.is_some() || has_mid) && let Some(cfg) = kaltura_config(pool).await? {
        let mo = match mo {
            Some(mo) => mo,
            None => discover(&req.ctx, &cfg, mid.as_deref().unwrap_or_default()).await?,
        };
        return kaltura_media_view(req, &mo, kind).await;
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
    // `load_media_object_from_service`'s `viewed!` (a before_action; nothing
    // since then wrote or depends on it)
    let wrote = match &mo {
        Some(m) => viewed(pool, m, None, req.ctx.clock.now_naive()).await?,
        None => false,
    };
    let res = crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await;
    let mut res = if wrote { res.map_err(|f| Fallback::after_write(f.0))? } else { res? };
    if kind != MediaViewKind::Info {
        res.headers_mut().remove("content-security-policy");
    }
    Ok(res)
}

/// `show` or `iframe_media_player` on a media object with Kaltura set up:
/// `viewed!`, then the media JSON (from Kaltura), as JSON or in the player.
async fn kaltura_media_view(req: Req, mo: &MediaObjectRow, kind: MediaViewKind) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shell = if kind != MediaViewKind::Info {
        Some(if req.ctx.login.is_none() { Shell::load_anonymous(&req).await? } else { Shell::load(&req).await? })
    } else {
        None
    };
    let wrote = viewed(pool, mo, None, req.ctx.clock.now_naive()).await?;
    let after = |f: Fallback| if wrote && f.0 != Fallback::RAISED.0 { Fallback::after_write(f.0) } else { f };
    let call = Call { origin: format!("{}://{}", req.scheme, req.host), ctx: req.ctx.clone(), params: req.params.clone(), enc: Encoding::default() };
    let body = media_object_api_json(&call, mo, &[]).await.map_err(after)?;
    let Some(shell) = shell else {
        // a page (non-XHR) request: `cache_buster`
        let mut res = call.json(body);
        super::w16_b2::apply_cache_buster(&mut res, false);
        return Ok(res);
    };
    let mut env = Map::new();
    env.insert("media_object".into(), body);
    env.insert("attachment".into(), json!(false));
    super::media_player::iframe_page(&req, &shell, format!("Video Player - {}", mo.title.as_deref().unwrap_or_default()), env, Vec::new())
        .await
        .map_err(after)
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
    let bust = cache_buster(&req);
    let res = api::serve(app, req, move |call| redirect_action(call, media_object_id, attachment_id, headers, json_req)).await;
    bust_cache(res, bust)
}

async fn authenticated_redirect(
    call: &Call,
    config: &KalturaConfig,
    mo: Option<&MediaObjectRow>,
) -> Result<Response, Fallback> {
    use super::kaltura::{Client, get};
    let mo = mo.ok_or_else(|| Fallback::nil_method("media_sources"))?;
    let sources = Client::new(&call.ctx, config)?.media_sources(Some(&mo.media_id)).await?;
    let bitrate = call.params.get("bitrate").unwrap_or_default();
    let source = sources.iter().find(|s| get(s, "bitrate").unwrap_or_default() == bitrate)
        .or_else(|| sources.iter().min_by_key(|s| get(s, "bitrate").map(api::paginate::ruby_to_i)))
        .ok_or_else(|| Fallback::nil_method("[]"))?;
    let url = get(source, "url").unwrap_or_default();
    let (status, body) = match crate::canvas_http::media_location(url, call.ctx.app.test_mode).await {
        Ok((200..=299, location)) => return Ok(crate::redirect::found(&location)),
        Ok((status, _)) => (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            "CanvasHttp::InvalidResponseCodeError".to_owned()),
        Err(e) => (StatusCode::BAD_REQUEST, crate::canvas_http::ruby_error(&e, url).1),
    };
    let mut res = (status, body).into_response();
    super::w16_b2::apply_cache_buster(&mut res, false);
    Ok(res)
}

async fn redirect_action(
    call: Call,
    media_object_id: Option<String>,
    attachment_id: Option<String>,
    headers: HeaderMap,
    json_req: bool,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (mo, current_attachment) = if let Some(ref raw_att) = attachment_id {
        let att_id = parse_numeric_id(raw_att)?;
        match check_attachment_media_perm(&call, att_id, "download").await? {
            Ok((att, mo)) => (mo, Some(att.id)),
            Err(res) => {
                if !json_req {
                    return Err(media_unauthorized());
                }
                return Ok(res);
            }
        }
    } else if let Some(ref mid) = media_object_id {
        let Some(mo) = mdb::find_media_object_by_media_id(pool, mid).await? else {
            if !json_req {
                return Err(media_unauthorized());
            }
            return Ok(unauthorized(&call));
        };
        (Some(mo), None)
    } else {
        (None, None)
    };
    let config = kaltura_config(pool).await?;
    let url = match &config {
        None => None,
        Some(config) => {
            let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
            if perm.ask(|p| p.feature_enabled(p.site_admin(), "authenticated_iframe_content")).await? {
                if let Some(mo) = &mo {
                    viewed(pool, mo, current_attachment, call.ctx.clock.now_naive()).await?;
                }
                return authenticated_redirect(&call, config, mo.as_ref()).await.map_err(Fallback::after_write);
            }
            // `CanvasKaltura::ClientV3#assetSwfUrl(params[:id])`: the route has no `:id`
            Some(format!(
                "https://{}/kwidget/wid/_{}/uiconf_id/{}/entry_id/",
                config.interp("domain")?,
                config.interp("partner_id")?,
                config.interp("player_ui_conf")?,
            ))
        }
    };
    // `@media_object&.viewed!` comes first in the action; the reads above can't see it
    if let Some(mo) = &mo {
        viewed(pool, mo, current_attachment, call.ctx.clock.now_naive()).await?;
    }
    Ok(match url {
        None => plain_text_ok("Media Objects not configured"),
        Some(url) => {
            let mut res = crate::redirect::found(&url);
            // `after_action :cache_buster`
            let xhr = headers
                .get("x-requested-with")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
            super::w16_b2::apply_cache_buster(&mut res, xhr);
            res
        }
    })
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
    let url = config.thumbnail_url(&entry, width, height, "ffffff", kind)?;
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
    let att_id = parse_numeric_id(&raw_att)?;
    let call = Call {
        origin: format!("{}://{}", req.scheme, req.host),
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: Encoding::default(),
    };
    let (att, mo) = match check_attachment_media_perm(&call, att_id, "download").await? {
        Ok(v) => v,
        Err(res) => {
            if json_req {
                let mut res = res;
                res.headers_mut().remove(header::WWW_AUTHENTICATE);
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
            return Err(Fallback::not_found_at(Default::default()));
        }
        req.ctx.localized = true;
        let mut shell = Shell::load(&req).await?;
        // `not_found` raises `ActionController::RoutingError`, rescued outside
        // `around_action :set_locale`, so Rails renders it in English.
        shell.locale = "en".into();
        if shell.root_settings.get("help_link_name").is_none() {
            shell.help_link_name = "Help".into();
            shell.help_link_name_json = "Help".into();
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
    let Some(mo) = mo else { unreachable!("rolling transcripts need a media object") };
    req.ctx.localized = true;
    let shell = if req.ctx.login.is_none() { Shell::load_anonymous(&req).await? } else { Shell::load(&req).await? };
    let pool = req.ctx.app.db.default_pool();
    let viewer = viewer_id(&call);
    let now = call.ctx.clock.now_naive();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let mut perm = FilePerm::load(&call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    let can_update = check_attachment_access(pool, &mut perm, &att, viewer, None, None, "update", domain_root, now).await?;
    drop(perm);
    let body = media_attachment_api_json(&call, &att, Some(&mo), can_update, true).await?;
    if json_req {
        return Ok(axum::response::Html(r#"<div id="immersive_view_container"></div>"#).into_response());
    }
    let mut p = Page {
        deferred_js_bundles: vec!["media_immersive_view"],
        body_classes: vec!["immersive-media-view", "content-only"],
        content: "<div id=\"immersive_view_container\"></div>".into(),
        ..Page::default()
    };
    p.env.insert("media_object".into(), body);
    page::render(&req, &shell, p).await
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
