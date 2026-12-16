use super::{Call, job_error, record};
use canvas_db::media_objects_rows as store;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::api::paginate::ruby_to_i;
use canvas_web_core::ctx::{Clock, Ctx};
use canvas_web_core::routes::files::{
    kaltura::{self, Client, SessionType},
    kaltura_config,
};
use canvas_web_files::routes::files::{convert_srt_to_wvtt, looks_like_ttml};
use chrono::TimeDelta;

pub(super) async fn client(env: &Env<'_>) -> Result<Client, JobError> {
    let cfg = kaltura_config(env.pool)
        .await
        .map_err(job_error)?
        .ok_or_else(|| JobError::new("undefined method '[]' for nil"))?;
    let app = super::super::app();
    let root = canvas_web_core::site_admin::default_at(app, env.now())
        .await
        .map_err(job_error)?;
    let ctx = Ctx::for_service(app, Clock::Frozen(env.now().and_utc()), root);
    let mut client = Client::new(&ctx, &cfg).map_err(job_error)?;
    client
        .start_session(SessionType::Admin, None)
        .await
        .map_err(job_error)?;
    Ok(client)
}

pub(super) async fn update_title(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let mo = store::find_media_object_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("MediaObject"))?;
    let client = client(env).await?;
    let result = client
        .get_request(
            "media",
            "update",
            &[
                ("ks", client.ks.clone()),
                ("entryId", Some(mo.media_id)),
                ("mediaEntry:name", mo.user_entered_title.clone()),
            ],
        )
        .await
        .map_err(job_error)?;
    if let Some(xml) = result {
        if kaltura::get(&kaltura::node_to_hash(&xml), "error").is_none() {
            sqlx::query("UPDATE media_objects SET title=$2,updated_at=$3 WHERE id=$1 AND title IS DISTINCT FROM $2")
                .bind(id).bind(mo.user_entered_title).bind(env.now()).execute(env.pool).await?;
        }
    }
    Ok(())
}

pub(super) async fn sync(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(&call.receiver, "MediaTrack")?;
    let Some(R::Int(attempt)) = call.keyword("attempt") else {
        return Err(JobError::new("missing keyword: :attempt"));
    };
    let (external, content): (String, String) =
        sqlx::query_as("SELECT external_id,content FROM media_tracks WHERE id=$1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("MediaTrack"))?;
    if *attempt > 48 {
        return save_track(env, id, "failed", &content).await;
    }
    let client = client(env).await?;
    let result = client
        .get_request(
            "captionAsset",
            "get",
            &[
                ("ks", client.ks.clone()),
                ("captionAssetId", Some(external.clone())),
            ],
        )
        .await
        .map_err(job_error)?;
    if let Some(xml) = result {
        let asset = kaltura::node_to_hash(&xml);
        match kaltura::get(&asset, "status") {
            Some("2") => {
                let content = client
                    .caption_asset_contents(&external)
                    .await
                    .map_err(job_error)?
                    .unwrap_or_default();
                return save_track(env, id, "ready", &content).await;
            }
            Some("-1") => return save_track(env, id, "failed", "").await,
            _ => save_track(env, id, "processing", "").await?,
        }
    }
    let interval =
        canvas_db::settings::get(env.pool, "asr_subtitles_sync_poll_interval_minutes").await?;
    let minutes = ruby_to_i(interval.as_deref().unwrap_or("60"));
    let global = canvas_web_core::routes::speedgrader::common::global_id(env.pool, id)
        .await
        .map_err(job_error)?;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("MediaTrack", id, "sync_asr_subtitles")
            .kwarg("attempt", R::Int(attempt + 1))
            .sender(if env.local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            }),
    );
    let opts = RubyOptions {
        strand: Strand::One(format!("asr_subtitle_sync:{global}")),
        run_at: Some(env.now() + TimeDelta::minutes(minutes)),
        shard_id: call.shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue caption sync: {e:?}")))?;
    Ok(())
}

async fn save_track(env: &Env<'_>, id: i64, state: &str, content: &str) -> Result<(), JobError> {
    if state == "ready" && content.trim().is_empty() {
        return Err(JobError::new("Validation failed: Content can't be blank"));
    }
    if looks_like_ttml(content) {
        return Err(JobError::new(
            "Validation failed: Content TTML tracks are not allowed because they are susceptible to xss attacks",
        ));
    }
    // belongs_to :media_object, touch: true. Processing polls with unchanged
    // attributes schedule another attempt without touching either record.
    sqlx::query(
        "WITH changed AS (
        UPDATE media_tracks SET workflow_state=$2,content=$3,
            webvtt_content=COALESCE($4,webvtt_content),updated_at=$5
        WHERE id=$1 AND (workflow_state IS DISTINCT FROM $2 OR content IS DISTINCT FROM $3
            OR (webvtt_content IS NULL AND $4 IS NOT NULL))
        RETURNING media_object_id)
        UPDATE media_objects SET updated_at=$5 WHERE id IN (SELECT media_object_id FROM changed)",
    )
    .bind(id)
    .bind(state)
    .bind(content)
    .bind(convert_srt_to_wvtt(content))
    .bind(env.now())
    .execute(env.pool)
    .await?;
    Ok(())
}

use canvas_core::yaml::{self, Value as Y};
use canvas_db::files_store;
use canvas_web_core::{canvas_http, file_store};

fn status(code: &str) -> &'static str {
    match code {
        "-2" => "ERROR_IMPORTING",
        "-1" => "ERROR_CONVERTING",
        "virusScan.ScanFailure" => "SCAN_FAILURE",
        "0" => "IMPORT",
        "virusScan.Infected" => "INFECTED",
        "1" => "PRECONVERT",
        "2" => "READY",
        "3" => "DELETED",
        "4" => "PENDING",
        "5" => "MODERATE",
        "6" => "BLOCKED",
        "7" => "NO_CONTENT",
        _ => "",
    }
}

fn entry<'a>(map: &'a mut Vec<(Y, Y)>, key: &str) -> &'a mut Y {
    let key = Y::Symbol(key.into());
    let i = map.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
        map.push((key, Y::Nil));
        map.len() - 1
    });
    &mut map[i].1
}

pub(super) async fn details(
    env: &Env<'_>,
    call: &Call,
    attempt: Option<i64>,
) -> Result<(), JobError> {
    let id = record(&call.receiver, "MediaObject")?;
    let mut mo = store::find_media_object_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("MediaObject"))?;
    let mut client = client(env).await?;
    let info = client.media_get(&mo.media_id).await.map_err(job_error)?;
    let assets = client
        .flavor_assets(Some(&mo.media_id))
        .await
        .map_err(job_error)?
        .unwrap_or_default();
    let mut data = match mo.data.as_deref() {
        None | Some("") => vec![],
        Some(raw) => match canvas_web_core::api::raised::yaml(raw).map_err(job_error)? {
            Y::Hash(map) => map,
            Y::Nil => vec![],
            _ => return Err(JobError::new("expected MediaObject data hash")),
        },
    };
    let mut current = None;
    if call.method == "updated_viewed_at_and_retrieve_details" {
        let time = canvas_web_core::api::raised::yaml(&yaml::encode_ruby(&call.args[0]))
            .map_err(job_error)?;
        // The initial data accessor initializes a serialized copy on nil.
        if mo.data.is_some() {
            record_view(&mut data, time)?;
        }
        if let Some(value) = call.args.get(1).filter(|v| !matches!(v, R::Nil)) {
            current = Some(record(value, "Attachment")?);
        }
    }
    if let Some(info) = info {
        let get = |key| kaltura::get(&info, key).unwrap_or_default();
        if mo.title.as_deref().is_none_or(|s| s.trim().is_empty()) {
            mo.title = kaltura::get(&info, "name").map(str::to_owned);
        }
        mo.media_type = Some(
            match ruby_to_i(get("mediaType")) {
                2 => "image/*",
                5 => "audio/*",
                _ => "video/*",
            }
            .into(),
        );
        mo.duration = Some(ruby_to_i(get("duration")) as i32);
        *entry(&mut data, "plays") = Y::Int(ruby_to_i(get("plays")));
        *entry(&mut data, "download_url") =
            kaltura::get(&info, "downloadUrl").map_or(Y::Nil, |s| Y::Str(s.into()));
        *entry(&mut data, "status") = Y::Str(status(get("status")).into());
        if let Some(old) = get("tags")
            .split(',')
            .map(str::trim)
            .find(|t| t.contains("old_id_"))
        {
            mo.old_media_id = Some(old.replacen("old_id_", "", 1));
        }
    }
    let extensions = entry(&mut data, "extensions");
    if matches!(extensions, Y::Nil | Y::Bool(false)) {
        *extensions = Y::Hash(vec![]);
    }
    let Y::Hash(extensions) = extensions else {
        return Err(JobError::new("expected media extensions hash"));
    };
    let mut total = 0i64;
    for mut asset in assets {
        if let Some(size) = kaltura::get(&asset, "size") {
            let size = ruby_to_i(size);
            total += size;
            mo.max_size = Some(
                i64::from(mo.max_size.unwrap_or(0))
                    .max(size)
                    .try_into()
                    .map_err(|_| JobError::new("media size out of range"))?,
            );
        }
        let ext = kaltura::get(&asset, "fileExt")
            .unwrap_or_default()
            .to_owned();
        let key = if ext.trim().is_empty() {
            if let Some((_, v)) = asset.iter_mut().find(|(k, _)| k == "fileExt") {
                *v = "none".into()
            } else {
                asset.push(("fileExt".into(), "none".into()))
            }
            "none"
        } else {
            &ext
        };
        *entry(extensions, key) = Y::Hash(
            asset
                .into_iter()
                .map(|(k, v)| (Y::Symbol(k), Y::Str(v)))
                .collect(),
        );
    }
    let has = |ext: &str| {
        extensions
            .iter()
            .any(|(k, v)| *k == Y::Symbol(ext.into()) && !matches!(v, Y::Nil | Y::Bool(false)))
    };
    let (mp3, mp4) = (has("mp3"), has("mp4"));
    let download = data.iter().find_map(|(key, v)| match (key, v) {
        (Y::Symbol(k), Y::Str(url)) if k == "download_url" && !url.trim().is_empty() => {
            Some(url.clone())
        }
        _ => None,
    });
    let raw = yaml::encode(&Y::Hash(data));
    let total = total.max(i64::from(mo.max_size.unwrap_or(0)));
    sqlx::query("UPDATE media_objects SET title=$2,media_type=$3,duration=$4,data=$5,old_media_id=$6,max_size=$7,total_size=$8,updated_at=$9
        WHERE id=$1 AND (title,media_type,duration,data,old_media_id,max_size,total_size)
        IS DISTINCT FROM ($2,$3,$4,$5,$6,$7,$8)")
        .bind(id).bind(&mo.title).bind(&mo.media_type).bind(mo.duration).bind(raw).bind(&mo.old_media_id)
        .bind(mo.max_size).bind(total).bind(env.now()).execute(env.pool).await?;
    let attachment = match current {
        Some(id) => Some(
            files_store::attachment_by_id(env.pool, id)
                .await?
                .ok_or_else(|| JobError::not_found("Attachment"))?,
        ),
        None => attachment(env, &mo).await?,
    };
    let pending = attachment.filter(|a| {
        matches!(
            a.workflow_state.as_deref(),
            Some("pending_upload" | "errored")
        )
    });
    if pending.is_none() && attempt.is_none() {
        return Ok(());
    }
    let sources = client
        .media_sources(Some(&mo.media_id))
        .await
        .map_err(job_error)?;
    if let Some(att) = pending {
        if !sources.is_empty() {
            download_attachment(env, &att, &sources, download).await?;
            if att.media_entry_id.as_deref() != Some(&mo.media_id) {
                sqlx::query("UPDATE attachments SET media_entry_id=$2 WHERE id=$1")
                    .bind(att.id)
                    .bind(&mo.media_id)
                    .execute(env.pool)
                    .await?;
            }
        }
    }
    let transcoded = !sources.is_empty()
        && (mp4
            || (mp3
                && sources
                    .iter()
                    .any(|s| kaltura::get(s, "fileExt") == Some("mp3"))));
    if let Some(attempt) = attempt
        .filter(|a| *a < 10 && !transcoded && mo.created_at > env.now() - TimeDelta::hours(6))
    {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("MediaObject", id, "retrieve_details_ensure_codecs")
                .arg(R::Int(attempt + 1))
                .sender(if env.local {
                    Sender::SelfObject
                } else {
                    Sender::Bypass
                }),
        );
        let opts = RubyOptions {
            run_at: Some(env.now() + TimeDelta::minutes(5 * attempt)),
            shard_id: call.shard_id,
            ..Default::default()
        };
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("queue media details: {e:?}")))?;
    }
    Ok(())
}

async fn attachment(
    env: &Env<'_>,
    mo: &store::MediaObjectRow,
) -> Result<Option<files_store::AttachmentRow>, JobError> {
    if let Some(id) = mo.attachment_id {
        return Ok(files_store::attachment_by_id(env.pool, id).await?);
    }
    let (Some(kind @ ("Account" | "Course" | "Group" | "User")), Some(context_id)) =
        (mo.context_type.as_deref(), mo.context_id)
    else {
        return Ok(None);
    };
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM attachments WHERE media_entry_id=$1)",
    )
    .bind(&mo.media_id)
    .fetch_one(env.pool)
    .await?
    {
        return Ok(None);
    }
    let uuid = canvas_web_core::ctx::random_alnum(40);
    let attrs = store::NewContextMediaObject {
        context_type: kind,
        context_id,
        user_id: mo.user_id.unwrap_or_default(),
        root_account_id: mo.root_account_id.unwrap_or_default(),
        media_id: &mo.media_id,
        media_type: mo.media_type.as_deref().unwrap_or_default(),
        title: mo.title.as_deref(),
        user_entered_title: mo.user_entered_title.as_deref(),
        attachment_uuid: &uuid,
        viewer_restrictions: &mo.viewer_restrictions_json,
        now: env.now(),
    };
    let mut tx = env.pool.begin().await?;
    let id = store::create_media_attachment(&mut tx, &attrs).await?;
    sqlx::query("UPDATE media_objects SET attachment_id=$2 WHERE id=$1")
        .bind(mo.id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE media_tracks SET attachment_id=$2 WHERE media_object_id=$1 AND attachment_id IS NULL")
        .bind(mo.id).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(files_store::attachment_by_id(env.pool, id).await?)
}

async fn download_attachment(
    env: &Env<'_>,
    att: &files_store::AttachmentRow,
    sources: &[kaltura::Node],
    download: Option<String>,
) -> Result<(), JobError> {
    let (url, ext) = if let Some(url) = download {
        (url, None)
    } else {
        let src = sources
            .iter()
            .find(|s| kaltura::get(s, "isOriginal") == Some("1"))
            .or_else(|| {
                sources
                    .iter()
                    .min_by_key(|s| ruby_to_i(kaltura::get(s, "bitrate").unwrap_or_default()))
            })
            .ok_or_else(|| JobError::new("missing media source"))?;
        (
            kaltura::get(src, "url").unwrap_or_default().to_owned(),
            kaltura::get(src, "fileExt"),
        )
    };
    let response = canvas_http::get(&url, 5, env.local)
        .await
        .map_err(|e| JobError::new(format!("media download: {e:?}")))?;
    if !(200..300).contains(&response.status) {
        return Err(JobError::new(format!(
            "media download returned {}",
            response.status
        )));
    }
    let mut display = att
        .display_name
        .clone()
        .unwrap_or_else(|| "Untitled".into());
    if let Some(ext) = ext.filter(|_| file_store::mimetype(&display) == "unknown/unknown") {
        display.push('.');
        display.push_str(ext);
    }
    let filename = file_store::sanitize_filename(&display);
    if matches!(filename.as_str(), "." | ".." | "") {
        return Err(JobError::new("invalid media filename"));
    }
    let store = file_store::LocalStore::from_env(env.local).map_err(job_error)?;
    let file = store
        .write(att.id, &filename, &response.body)
        .map_err(|e| JobError::new(e.to_string()))?;
    let saved = files_store::update_uploaded_attachment(
        env.pool,
        att.id,
        &filename,
        &display,
        file_store::mimetype(&display),
        file.size,
        &file.md5,
        env.now(),
    )
    .await?;
    file_store::handle_duplicates(env.pool, &saved, "rename", None, env.now()).await?;
    Ok(())
}

// Delayed views can finish out of order. Compare instants in UTC but retain
// the winning TimeWithZone object, including its original zone and precision.
fn record_view(data: &mut Vec<(Y, Y)>, time: Y) -> Result<(), JobError> {
    let last = entry(data, "last_viewed_at");
    let viewed = super::instant(&time)?;
    if matches!(last, Y::Nil) || viewed >= super::instant(last)? {
        *last = time;
    }
    Ok(())
}

#[test]
fn delayed_views_keep_the_latest_timestamp() {
    let now = chrono::NaiveDate::from_ymd_opt(2026, 7, 2)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let time =
        |dt| yaml::decode(&yaml::encode_ruby(&ruby::naive_utc_to_time_with_zone(dt))).unwrap();
    let mut data = vec![];
    record_view(&mut data, time(now)).unwrap();
    record_view(&mut data, time(now - TimeDelta::nanoseconds(1))).unwrap();
    assert_eq!(*entry(&mut data, "last_viewed_at"), time(now));
}
