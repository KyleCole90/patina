//! `MediaTracksController` routes (12 routes):
//! - `index`: `GET /api/v1/{media_objects,media_attachments}/{id}/media_tracks`
//! - `show`: `GET /{media_objects,media_attachments}/{id}/media_tracks/{track_id}`
//! - `create`: `POST /{media_objects,media_attachments}/{id}/media_tracks`
//! - `destroy`: `DELETE /{media_objects,media_attachments}/{id}/media_tracks/{track_id}`
//! - `update`: `PUT /api/v1/{media_objects,media_attachments}/{id}/media_tracks`
//! - `create_asr`: `POST /{media_objects,media_attachments}/{id}/asr`

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store as fdb;
use canvas_db::media_objects_rows::{self as mdb, MediaObjectRow, MediaTrackRow};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::AccountId;
use serde_json::{Map, Value, json};

use super::media_objects::{
    bust_cache, cache_buster, check_attachment_media_perm, media_object_api_json,
    media_object_grants_captions, params_str_list, wants_json,
};
use super::{FilePerm, check_attachment_access, parse_numeric_id, viewer_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{accept_language, unauthorized};

#[derive(Clone)]
enum MediaTarget {
    MediaObject(String),
    Attachment(String),
}

const VALID_KINDS: &[&str] = &["subtitles", "captions", "descriptions", "chapters", "metadata"];

pub fn is_valid_locale(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
}

pub fn looks_like_ttml(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while let Some(pos) = lower[i..].find("<tt") {
        let idx = i + pos + 3;
        if idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            let mut j = idx;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if lower[j..].starts_with("xml") {
                return true;
            }
        }
        i = idx;
    }
    false
}

/// `MediaTrack#convert_srt_to_wvtt`.
/// `None` for content Rails leaves alone (blank, or already WebVTT).
pub fn convert_srt_to_wvtt(content: &str) -> Option<String> {
    if content.trim().is_empty() || content.contains("WEBVTT") {
        return None;
    }
    let mut s = content.replace("\r\n", "\n");
    // `gsub!(/(:|^)(\d)(,|:)/, '\10\2\3')` (repeat for overlapping matches like `0:0:0,000`)
    let mut prev = String::new();
    while s != prev {
        prev = s.clone();
        s = pad_single_digit_time(&s);
    }
    // `gsub!(/([0-9]{2}:[0-9]{2}:[0-9]{2})(,)([0-9]{3})/, '\1.\3')`
    s = replace_srt_comma(&s);
    Some(format!("WEBVTT\n\n{s}").trim().to_string())
}

fn pad_single_digit_time(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 8);
    let mut i = 0;
    while i < b.len() {
        let at_line_start = i == 0 || b[i - 1] == b'\n';
        if at_line_start && i + 1 < b.len() && b[i].is_ascii_digit() && matches!(b[i + 1], b',' | b':') {
            out.push('0');
            out.push(b[i] as char);
            out.push(b[i + 1] as char);
            i += 2;
        } else if b[i] == b':' && i + 2 < b.len() && b[i + 1].is_ascii_digit() && matches!(b[i + 2], b',' | b':') {
            out.push(':');
            out.push('0');
            out.push(b[i + 1] as char);
            out.push(b[i + 2] as char);
            i += 3;
        } else {
            // Preserve UTF-8 characters safely
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn replace_srt_comma(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if i + 12 <= b.len()
            && b[i].is_ascii_digit()
            && b[i + 1].is_ascii_digit()
            && b[i + 2] == b':'
            && b[i + 3].is_ascii_digit()
            && b[i + 4].is_ascii_digit()
            && b[i + 5] == b':'
            && b[i + 6].is_ascii_digit()
            && b[i + 7].is_ascii_digit()
            && b[i + 8] == b','
            && b[i + 9].is_ascii_digit()
            && b[i + 10].is_ascii_digit()
            && b[i + 11].is_ascii_digit()
        {
            out.push_str(&s[i..i + 8]);
            out.push('.');
            out.push_str(&s[i + 9..i + 12]);
            i += 12;
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn track_errors(locale: &str, kind: &str, content: &str) -> Vec<api::error::RecordError<'static>> {
    let mut errors = Vec::new();
    if !VALID_KINDS.contains(&kind) {
        errors.push(("kind", "is not included in the list", "inclusion"));
    }
    if content.trim().is_empty() {
        errors.push(("content", "can't be blank", "blank"));
    }
    if !is_valid_locale(locale) {
        errors.push(("locale", "is invalid", "invalid"));
    }
    if looks_like_ttml(content) {
        errors.push(("content", "TTML tracks are not allowed because they are susceptible to xss attacks", "invalid"));
    }
    errors
}

fn media_track_api_json(t: &MediaTrackRow, include: &[String]) -> Value {
    let asr = t.kind.as_deref() == Some("subtitles") && t.external_id.as_deref().is_some_and(|s| !s.is_empty());
    let mut m = Map::new();
    m.insert("id".into(), json!(t.id));
    m.insert("locale".into(), json!(t.locale));
    m.insert("kind".into(), json!(t.kind));
    m.insert("workflow_state".into(), json!(t.workflow_state));
    m.insert("asr".into(), json!(asr));
    m.insert("media_object_id".into(), json!(t.media_object_id));
    m.insert("user_id".into(), json!(t.user_id));
    for field in include {
        match field.as_str() {
            "content" => {
                m.insert("content".into(), json!(t.content));
            }
            "webvtt_content" => {
                // `super || content`
                m.insert("webvtt_content".into(), json!(t.webvtt_content.as_deref().unwrap_or(&t.content)));
            }
            "updated_at" => {
                m.insert("updated_at".into(), canvas_serializers::time(Some(t.updated_at)));
            }
            "created_at" => {
                m.insert("created_at".into(), canvas_serializers::time(Some(t.created_at)));
            }
            _ => {}
        }
    }
    Value::Object(m)
}

async fn load_and_check(
    call: &Call,
    target: &MediaTarget,
    access_type: &str,
) -> Result<Result<(Option<fdb::AttachmentRow>, Option<MediaObjectRow>), Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match target {
        MediaTarget::Attachment(raw_att) => {
            let att_id = parse_numeric_id(raw_att)?;
            match check_attachment_media_perm(call, att_id, access_type).await? {
                Ok((att, mo)) => Ok(Ok((Some(att), mo))),
                Err(res) => Ok(Err(res)),
            }
        }
        MediaTarget::MediaObject(mid) => {
            let Some(mo) = mdb::find_media_object_by_media_id(pool, mid).await? else {
                return Ok(Err(unauthorized(call)));
            };
            Ok(Ok((None, Some(mo))))
        }
    }
}

async fn can_captions(
    call: &Call,
    att: Option<&fdb::AttachmentRow>,
    mo: Option<&MediaObjectRow>,
    right: &str,
) -> Result<bool, Fallback> {
    if let Some(att) = att {
        let pool = call.ctx.app.db.default_pool();
        let viewer = viewer_id(call);
        let now = call.ctx.clock.now_naive();
        let domain_root = AccountId(call.ctx.domain_root_account.id);
        let mut perm = FilePerm::load(call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
        // `Attachment` policy `:add_captions` and `:delete_captions` both map to `:update`
        return check_attachment_access(pool, &mut perm, att, viewer, None, None, "update", domain_root, now).await;
    }
    if let Some(mo) = mo {
        return media_object_grants_captions(call, mo, right).await;
    }
    Ok(false)
}

// ===========================================================================
// 1. index (GET /api/v1/{media_objects,media_attachments}/{id}/media_tracks)
// ===========================================================================

pub(super) async fn index_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve(app, req, move |call| index_action(call, MediaTarget::MediaObject(media_object_id), lang)).await, bust)
}

pub(super) async fn index_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve(app, req, move |call| index_action(call, MediaTarget::Attachment(attachment_id), lang)).await, bust)
}

async fn index_action(call: Call, target: MediaTarget, lang: Option<String>) -> Result<Response, Fallback> {
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let (att, mo) = match load_and_check(&call, &target, "download").await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let include = params_str_list(&call.params, "include");
    let tracks = if let Some(att) = att {
        mdb::media_tracks_include_originals(pool, att.id, mo.as_ref().map(|m| m.id), mo.as_ref().and_then(|m| m.attachment_id)).await?
    } else if let Some(mo) = mo {
        mdb::media_tracks_for_object_user(pool, mo.id, me).await?
    } else {
        vec![]
    };
    let out: Vec<Value> = tracks.iter().map(|t| media_track_api_json(t, &include)).collect();
    Ok(call.json(Value::Array(out)))
}

// ===========================================================================
// 2. show (GET /{media_objects,media_attachments}/{id}/media_tracks/{track_id})
// ===========================================================================

pub(super) async fn show_by_media_object(
    State(app): State<AppState>,
    Path((media_object_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_show(app, req, MediaTarget::MediaObject(media_object_id), id).await
}

pub(super) async fn show_by_attachment(
    State(app): State<AppState>,
    Path((attachment_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_show(app, req, MediaTarget::Attachment(attachment_id), id).await
}

async fn serve_show(app: AppState, req: Request, target: MediaTarget, raw_id: String) -> Response {
    let json_req = wants_json(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve(app, req, move |call| show_action(call, target, raw_id, json_req)).await, bust)
}

async fn show_action(
    call: Call,
    target: MediaTarget,
    raw_id: String,
    json_req: bool,
) -> Result<Response, Fallback> {
    let track_id = parse_numeric_id(&raw_id)?;
    let (att, mo) = match load_and_check(&call, &target, "download").await? {
        Ok(v) => v,
        Err(res) => {
            if !json_req {
                return Err(super::media_objects::media_unauthorized());
            }
            return Ok(res);
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let tracks = if let Some(att) = att {
        mdb::media_tracks_include_originals(pool, att.id, mo.as_ref().map(|m| m.id), mo.as_ref().and_then(|m| m.attachment_id)).await?
    } else if let Some(mo) = mo {
        mdb::media_tracks_for_object_all(pool, mo.id).await?
    } else {
        vec![]
    };
    let Some(track) = tracks.into_iter().find(|t| t.id == track_id) else {
        if json_req {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "errors": [{ "message": "The specified resource does not exist." }] }),
            )));
        }
        // `@media_object.media_tracks.find(params[:id])` raises RecordNotFound
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::default()));
    };
    if looks_like_ttml(&track.content) {
        return Err(Fallback::RECORD_INVALID);
    }
    let body = track.webvtt_content.unwrap_or(track.content);
    let mut res = (StatusCode::OK, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    // `stale?(etag: @media_track)`: the middleware compares the weak
    // validator against If-None-Match after authorization and validation.
    let key = format!("media_tracks/{}-{}", track.id, track.updated_at.format("%Y%m%d%H%M%S%6f"));
    let digest = crate::file_store::md5_hex(key.as_bytes());
    h.insert(header::ETAG, HeaderValue::from_str(&format!("W/\"{digest}\"")).expect("hex"));
    let last_mod = track.updated_at.and_utc().format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    if let Ok(v) = HeaderValue::from_str(&last_mod) {
        h.insert(header::LAST_MODIFIED, v);
    }
    Ok(res)
}

// ===========================================================================
// 3. create (POST /{media_objects,media_attachments}/{id}/media_tracks)
// ===========================================================================

pub(super) async fn create_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| create_action(call, MediaTarget::MediaObject(media_object_id), lang)).await, bust)
}

pub(super) async fn create_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| create_action(call, MediaTarget::Attachment(attachment_id), lang)).await, bust)
}

async fn create_action(call: Call, target: MediaTarget, lang: Option<String>) -> Result<Response, Fallback> {
    if let Some(mut res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        // The web endpoint returns JSON without the API's bearer challenge.
        res.headers_mut().remove(header::WWW_AUTHENTICATE);
        return Ok(res);
    }
    let (att, mo) = match load_and_check(&call, &target, "update").await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if !can_captions(&call, att.as_ref(), mo.as_ref(), "add_captions").await? {
        return Ok(unauthorized(&call));
    }
    let Some(mo) = mo else {
        // raised outside any `respond_to`: the 500 page stays text/html
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { before_format: true, ..Default::default() });
        return Err(Fallback::nil_method("media_tracks"));
    };
    let exclude = params_str_list(&call.params, "exclude");
    let locale = call.params.get("locale").unwrap_or("");
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let existing = if let Some(ref a) = att {
        mdb::find_track_for_attachment(pool, a.id, mo.id, locale).await?
    } else {
        mdb::find_track_for_media_object(pool, mo.id, me, locale, mo.attachment_id).await?
    };
    let kind = call.params.get("kind")
        .or_else(|| existing.as_ref()?.kind.as_deref())
        .unwrap_or("subtitles");
    let content = call.params.get("content")
        .or_else(|| existing.as_ref().map(|t| t.content.as_str()))
        .unwrap_or("");
    if !track_errors(locale, kind, content).is_empty() {
        return Err(Fallback::RECORD_INVALID);
    }
    let webvtt = convert_srt_to_wvtt(content);
    let save_att_id = att.as_ref().map(|a| a.id).or(mo.attachment_id);
    let now = call.ctx.clock.now_naive();
    let was_new = existing.is_none();
    let saved = mdb::upsert_media_track(
        pool,
        existing.as_ref().map(|t| t.id),
        me,
        mo.id,
        save_att_id,
        kind,
        locale,
        content,
        webvtt.as_deref(),
        now,
    )
    .await?;
    if let Some(aid) = save_att_id {
        let att_mid = match &att {
            Some(a) if a.id == aid => a.migration_id.clone(),
            _ => canvas_db::master_courses::attachment_migration_id(pool, aid).await?,
        };
        crate::master_courses::mark_collection_downstream_if_child(
            pool,
            "Attachment",
            aid,
            att_mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::MediaTrack,
            &["attachment_id", "content", "locale", "media_object_id", "webvtt_content"],
            was_new,
            now,
        )
        .await?;
    }

    if att.is_some() {
        Ok(call.json(media_track_api_json(&saved, &[])))
    } else {
        let mut mo_after = mo;
        mo_after.updated_at = now;
        let body = media_object_api_json(&call, &mo_after, &exclude)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        Ok(call.json(body))
    }
}

// ===========================================================================
// 4. destroy (DELETE /{media_objects,media_attachments}/{id}/media_tracks/{track_id})
// ===========================================================================

pub(super) async fn destroy_by_media_object(
    State(app): State<AppState>,
    Path((media_object_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| destroy_action(call, MediaTarget::MediaObject(media_object_id), id, lang)).await, bust)
}

pub(super) async fn destroy_by_attachment(
    State(app): State<AppState>,
    Path((attachment_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| destroy_action(call, MediaTarget::Attachment(attachment_id), id, lang)).await, bust)
}

async fn destroy_action(
    call: Call,
    target: MediaTarget,
    raw_id: String,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    if let Some(mut res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        // The web endpoint returns JSON without the API's bearer challenge.
        res.headers_mut().remove(header::WWW_AUTHENTICATE);
        return Ok(res);
    }
    let track_id = parse_numeric_id(&raw_id)?;
    let (att, mo) = match load_and_check(&call, &target, "update").await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if !can_captions(&call, att.as_ref(), mo.as_ref(), "delete_captions").await? {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let tracks = if let Some(ref a) = att {
        mdb::media_tracks_include_originals(pool, a.id, mo.as_ref().map(|m| m.id), mo.as_ref().and_then(|m| m.attachment_id)).await?
    } else if let Some(ref m) = mo {
        mdb::media_tracks_for_object_all(pool, m.id).await?
    } else {
        vec![]
    };
    let Some(track) = tracks.into_iter().find(|t| t.id == track_id) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "The specified resource does not exist." }] }),
        )));
    };
    let track_att_mid = if let Some(tid) = track.attachment_id {
        let mid = canvas_db::master_courses::attachment_migration_id(pool, tid).await?;
        if crate::master_courses::is_editing_restricted(
            pool,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::Attachment,
            canvas_db::master_courses::EditType::Only(canvas_db::master_courses::LockType::Content),
        )
        .await?
        {
            return Ok(unauthorized(&call));
        }
        Some((tid, mid))
    } else {
        None
    };
    let now = call.ctx.clock.now_naive();
    mdb::delete_media_track(pool, track.id, track.media_object_id, now).await?;
    if let Some((tid, mid)) = track_att_mid {
        crate::master_courses::mark_collection_downstream_if_child(
            pool,
            "Attachment",
            tid,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::MediaTrack,
            &[],
            true,
            now,
        )
        .await?;
    }
    // by media object: `media_object_api_json(@media_object, ...)`, sources included
    if let (None, Some(mo)) = (&att, &mo) {
        let body = media_object_api_json(&call, mo, &[]).await.map_err(Fallback::after_write)?;
        return Ok(call.json(body));
    }
    Ok(call.json(media_track_api_json(&track, &[])))
}

// ===========================================================================
// 5. update (PUT /api/v1/{media_objects,media_attachments}/{id}/media_tracks)
// ===========================================================================

pub(super) async fn update_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    serve_update(app, req, MediaTarget::MediaObject(media_object_id)).await
}

pub(super) async fn update_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    serve_update(app, req, MediaTarget::Attachment(attachment_id)).await
}

async fn serve_update(app: AppState, req: Request, target: MediaTarget) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    // Rails parses request.body before deep munge removes nil array elements.
    // Keep the body intact for authentication and error reporting, too.
    let Ok(bytes) = axum::body::to_bytes(body, 2 * 1024 * 1024).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let req = Request::from_parts(parts, axum::body::Body::from(bytes.clone()));
    api::serve_json_any(app, req, move |call| async move { update_action(call, target, &bytes, lang).await }).await
}

async fn update_action(
    call: Call,
    target: MediaTarget,
    raw_body: &[u8],
    lang: Option<String>,
) -> Result<Response, Fallback> {
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let (att, mo) = match load_and_check(&call, &target, "update").await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let Some(mo) = mo else {
        return Err(Fallback::nil_method("grants_all_rights?"));
    };
    let can_add = media_object_grants_captions(&call, &mo, "add_captions").await?;
    let can_del = media_object_grants_captions(&call, &mo, "delete_captions").await?;
    if !(can_add && can_del) {
        // Rails `return unless @media_object.grants_all_rights?...` renders 204 No Content!
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let parsed: Value = serde_json::from_slice(raw_body).map_err(|_| {
        Fallback::raised("JSON::ParserError", format!("unexpected token at '{}'", String::from_utf8_lossy(raw_body)))
    })?;
    let items: &[Value] = match &parsed {
        Value::Array(items) => items,
        Value::Null | Value::Bool(false) => &[],
        Value::Object(obj) if obj.is_empty() => &[],
        Value::Object(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
        other => return Err(Fallback::raised("NoMethodError", format!("undefined method 'pluck' for {other}"))),
    };
    // Array#pluck runs before any removal. update! validates individual
    // captions later, after all removals and any earlier successful edits.
    let mut new_locales = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::Null => return Err(Fallback::nil_method("[]")),
            Value::Object(_) | Value::String(_) => {}
            _ => return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
        }
        if let Some(locale) = item.get("locale").and_then(Value::as_str) {
            new_locales.push(locale);
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let existing = if let Some(ref a) = att {
        mdb::media_tracks_include_originals(pool, a.id, Some(mo.id), mo.attachment_id).await?
    } else {
        mdb::media_tracks_for_object_all(pool, mo.id).await?
    };
    let to_remove: Vec<i64> = existing
        .iter()
        .filter(|t| t.locale.as_deref().is_none_or(|loc| !new_locales.contains(&loc)))
        .map(|t| t.id)
        .collect();
    let mut removed_att_mids: Vec<(i64, Option<String>)> = Vec::new();
    for t in &existing {
        if to_remove.contains(&t.id) {
            if let Some(tid) = t.attachment_id {
                let mid = canvas_db::master_courses::attachment_migration_id(pool, tid).await?;
                if crate::master_courses::is_editing_restricted(
                    pool,
                    mid.as_deref(),
                    canvas_db::master_courses::RestrictedModel::Attachment,
                    canvas_db::master_courses::EditType::Only(canvas_db::master_courses::LockType::Content),
                )
                .await?
                {
                    return Ok(unauthorized(&call));
                }
                removed_att_mids.push((tid, mid));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    for tid in to_remove {
        mdb::delete_media_track(pool, tid, mo.id, now).await?;
    }
    for (aid, mid) in removed_att_mids {
        crate::master_courses::mark_collection_downstream_if_child(
            pool,
            "Attachment",
            aid,
            mid.as_deref(),
            canvas_db::master_courses::RestrictedModel::MediaTrack,
            &[],
            true,
            now,
        )
        .await?;
    }
    let save_att_id = att.as_ref().map(|a| a.id).or(mo.attachment_id);
    let save_att_mid = match save_att_id {
        Some(aid) => match &att {
            Some(a) if a.id == aid => a.migration_id.clone(),
            _ => canvas_db::master_courses::attachment_migration_id(pool, aid).await?,
        },
        None => None,
    };
    for item in items {
        let Some(content) = item.get("content").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let locale = item.get("locale").and_then(Value::as_str).unwrap_or("");
        let cur = if let Some(ref a) = att {
            mdb::find_track_for_attachment(pool, a.id, mo.id, locale).await?
        } else {
            mdb::find_track_for_media_object(pool, mo.id, me, locale, mo.attachment_id).await?
        };
        let kind = item.get("kind").and_then(Value::as_str)
            .or_else(|| cur.as_ref()?.kind.as_deref())
            .unwrap_or("subtitles");
        let errors = track_errors(locale, kind, content);
        if !errors.is_empty() {
            return Ok(api::error::record_invalid(&call, &errors));
        }
        let was_new = cur.is_none();
        let webvtt = convert_srt_to_wvtt(content);
        mdb::upsert_media_track(
            pool,
            cur.as_ref().map(|t| t.id),
            me,
            mo.id,
            save_att_id,
            kind,
            locale,
            content,
            webvtt.as_deref(),
            now,
        )
        .await?;
        if let Some(aid) = save_att_id {
            crate::master_courses::mark_collection_downstream_if_child(
                pool,
                "Attachment",
                aid,
                save_att_mid.as_deref(),
                canvas_db::master_courses::RestrictedModel::MediaTrack,
                &["attachment_id", "content", "locale", "media_object_id", "webvtt_content"],
                was_new,
                now,
            )
            .await?;
        }
    }

    // `index`
    let include = params_str_list(&call.params, "include");
    let final_tracks = if let Some(ref a) = att {
        mdb::media_tracks_include_originals(pool, a.id, Some(mo.id), mo.attachment_id).await?
    } else {
        mdb::media_tracks_for_object_user(pool, mo.id, me).await?
    };
    let out: Vec<Value> = final_tracks.iter().map(|t| media_track_api_json(t, &include)).collect();
    Ok(call.json(Value::Array(out)))
}

// ===========================================================================
// 6. create_asr (POST /{media_objects,media_attachments}/{id}/asr)
// ===========================================================================

pub(super) async fn create_asr_by_media_object(
    State(app): State<AppState>,
    Path(media_object_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| create_asr_action(call, MediaTarget::MediaObject(media_object_id), lang)).await, bust)
}

pub(super) async fn create_asr_by_attachment(
    State(app): State<AppState>,
    Path(attachment_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let bust = cache_buster(&req);
    bust_cache(api::serve_json(app, req, move |call| create_asr_action(call, MediaTarget::Attachment(attachment_id), lang)).await, bust)
}

async fn create_asr_action(call: Call, target: MediaTarget, lang: Option<String>) -> Result<Response, Fallback> {
    if let Some(res) = super::super::groups_collab::api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let (att, mo) = match load_and_check(&call, &target, "update").await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let env = crate::routes::graphql::flag_env(&call).await?;
    let flag_target = canvas_flags::Target::account(&env, call.ctx.domain_root_account.id).await?;
    if !env.feature_enabled(&flag_target, "rce_asr_captioning_improvements").await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        )));
    }
    if !can_captions(&call, att.as_ref(), mo.as_ref(), "add_captions").await? {
        return Ok(unauthorized(&call));
    }
    let Some(mo) = mo else {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "error": "Media object not found or not yet processed" }),
        )));
    };
    let locale = call.params.get("locale").unwrap_or("");
    if !is_valid_locale(locale) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid or missing locale parameter" }),
        )));
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let existing = if let Some(ref a) = att {
        mdb::find_track_for_attachment(pool, a.id, mo.id, locale).await?
    } else {
        mdb::find_track_for_media_object(pool, mo.id, me, locale, mo.attachment_id).await?
    };
    let created = existing.is_none();
    let track = if let Some(track) = existing {
        track
    } else {
        use super::kaltura::{Client, SessionType, get};
        use canvas_jobs::ruby as rj;
        let cfg = super::kaltura_config(pool).await?.ok_or_else(|| Fallback::nil_method("[]"))?;
        let mut client = Client::new(&call.ctx, &cfg)?;
        client.start_session(SessionType::Admin, None).await?;
        let Some(asset) = client.create_caption_asset(&mo.media_id, locale).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "Failed to create caption asset" }),
            )));
        };
        let external_id = get(&asset, "id");
        let (state, content) = match get(&asset, "status") {
            Some("2") => ("ready", client.caption_asset_contents(external_id.unwrap_or_default()).await?.unwrap_or_default()),
            Some("-1") => ("failed", String::new()),
            _ => ("processing", String::new()),
        };
        if (content.trim().is_empty() && (state == "ready" || external_id.is_none())) || looks_like_ttml(&content) {
            return Err(Fallback::RECORD_INVALID);
        }
        let now = call.ctx.clock.now_naive();
        let attachment_id = att.as_ref().map(|a| a.id).or(mo.attachment_id);
        let track = mdb::save_media_track(
            pool, None, me, mo.id, attachment_id, "subtitles", locale, &content,
            convert_srt_to_wvtt(&content).as_deref(), now, external_id, state,
        ).await.map_err(Fallback::after_write)?;
        if state == "processing" {
            let interval = canvas_db::settings::get(pool, "asr_subtitles_sync_poll_interval_minutes")
                .await.map_err(Fallback::after_write)?;
            let minutes = api::paginate::ruby_to_i(interval.as_deref().unwrap_or("60"));
            let global_id = crate::routes::speedgrader::common::global_id(pool, track.id).await.map_err(Fallback::after_write)?;
            let job = rj::RubyJob::PerformableMethod(
                rj::PerformableMethod::on_record("MediaTrack", track.id, "sync_asr_subtitles")
                    .kwargs(vec![("attempt".into(), rj::RubyValue::Int(1))])
                    .sender(rj::Sender::SelfObject),
            );
            let opts = rj::RubyOptions {
                strand: canvas_jobs::queue::Strand::One(format!("asr_subtitle_sync:{global_id}")),
                run_at: Some(now + chrono::Duration::minutes(minutes as i64)),
                shard_id: rj::shard_id_from_default(canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?),
                ..Default::default()
            };
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            rj::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
        }
        track
    };
    if att.is_some() {
        Ok(call.json(media_track_api_json(&track, &[])))
    } else {
        let exclude = params_str_list(&call.params, "exclude");
        let body = media_object_api_json(&call, &mo, &exclude).await;
        let body = if created { body.map_err(Fallback::after_write)? } else { body? };
        Ok(call.json(body))
    }
}
