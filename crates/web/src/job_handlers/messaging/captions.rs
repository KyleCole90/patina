use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, job_error, media, record,
    ruby, text,
};
use canvas_db::media_objects_rows::{self as store, MediaObjectRow};
use canvas_jobs::ruby::Sender;
use canvas_web_core::routes::files::kaltura::{self, SessionType};
use canvas_web_files::routes::files::{convert_srt_to_wvtt, is_valid_locale, looks_like_ttml};
use chrono::TimeDelta;

const POLL: &str = "poll_if_we_can_request_captions_yet";
const START: &str = "request_to_start_caption_generation";
const CHECK: &str = "check_if_captions_are_ready";

async fn enqueue(
    env: &Env<'_>,
    call: &Call,
    job: PerformableMethod,
    retry: Option<i64>,
) -> Result<(), JobError> {
    let job = RubyJob::PerformableMethod(job.sender(if env.local {
        Sender::SelfObject
    } else {
        Sender::Bypass
    }));
    let opts = RubyOptions {
        run_at: retry.map(|a| env.now() + TimeDelta::seconds(5 + a.pow(4))),
        shard_id: call.shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue captions: {e:?}")))?;
    Ok(())
}

async fn status(env: &Env<'_>, id: i64, value: &str) -> Result<(), JobError> {
    sqlx::query("UPDATE media_objects SET auto_caption_status=$2,updated_at=$3 WHERE id=$1 AND auto_caption_status IS DISTINCT FROM $2")
        .bind(id).bind(value).bind(env.now()).execute(env.pool).await?;
    Ok(())
}

async fn has_track(
    env: &Env<'_>,
    mo: &MediaObjectRow,
    kind: Option<&str>,
) -> Result<bool, JobError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM media_tracks WHERE media_object_id=$1
          AND (attachment_id IS NULL OR attachment_id=$2) AND ($3::text IS NULL OR kind=$3))",
    )
    .bind(mo.id)
    .bind(mo.attachment_id)
    .bind(kind)
    .fetch_one(env.pool)
    .await?)
}

pub(super) async fn request(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::Int(attempt @ 1..)) = call.keyword("attempt") else {
        return Err(JobError::new("invalid caption attempt"));
    };
    let id = record(&call.receiver, "MediaObject")?;
    let mo = store::find_media_object_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("MediaObject"))?;
    // `media_sources` starts its own session, as Rails' does.
    let mut client = media::sessionless_client(env).await?;
    if client
        .media_sources(Some(&mo.media_id))
        .await
        .map_err(job_error)?
        .is_empty()
    {
        if *attempt > 10 {
            return Ok(());
        }
        let job = PerformableMethod::on_record("MediaObject", id, "request_captions")
            .kwarg("attempt", R::Int(attempt + 1));
        return enqueue(env, call, job, Some(*attempt)).await;
    }
    status(env, id, "processing").await?;
    if !mo
        .media_type
        .as_deref()
        .is_some_and(|s| s.contains("video"))
        || has_track(env, &mo, Some("subtitles")).await?
    {
        return status(env, id, "failed_initial_validation").await;
    }
    sqlx::query("UPDATE media_objects SET auto_caption_media_id=$2,updated_at=$3 WHERE id=$1 AND auto_caption_media_id IS DISTINCT FROM $2")
        .bind(id).bind(&mo.media_id).bind(env.now()).execute(env.pool).await?;
    let fields = vec![
        (R::Str("media_object".into()), call.receiver.clone()),
        (R::Str("type".into()), mo.media_type.map_or(R::Nil, R::Str)),
        (R::Str("title".into()), mo.title.map_or(R::Nil, R::Str)),
        (R::Str("media_id".into()), R::Str(mo.media_id)),
    ];
    enqueue(
        env,
        call,
        PerformableMethod::on_object("VideoCaptionService", fields, POLL),
        None,
    )
    .await
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::Object { ivars, .. } = &call.receiver else {
        return Err(JobError::new("expected VideoCaptionService"));
    };
    let get = |key: &str| {
        ivars
            .iter()
            .find(|(k, _)| text(k) == Some(key))
            .map(|(_, v)| v)
            .unwrap_or(&R::Nil)
    };
    let id = record(get("media_object"), "MediaObject")?;
    let mo = store::find_media_object_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("MediaObject"))?;
    let media_id = text(get("media_id")).ok_or_else(|| JobError::new("missing media ID"))?;
    let attempt = match call.args.as_slice() {
        [] => 1,
        [R::Int(a @ 1..)] => *a,
        _ => return Err(JobError::new("invalid caption attempt")),
    };
    // Rails' `kaltura_client` starts a new session on every call.
    let mut client = media::client(env).await?;
    let mut fields = ivars.clone();
    let next = match call.method.as_str() {
        POLL => client
            .media_get(media_id)
            .await
            .map_err(job_error)?
            .filter(|node| kaltura::get(node, "status") == Some("2"))
            .map(|_| START),
        START => {
            let xml = client
                .get_request(
                    "captionAsset",
                    "add",
                    &[
                        ("ks", client.ks.clone()),
                        ("entryId", Some(media_id.into())),
                    ],
                )
                .await
                .map_err(job_error)?;
            let asset = xml
                .as_deref()
                .map(kaltura::node_to_hash)
                .unwrap_or_default();
            let caption = kaltura::get(&asset, "id");
            let value = caption.map_or(R::Nil, |s| R::Str(s.into()));
            if let Some((_, v)) = fields
                .iter_mut()
                .find(|(k, _)| text(k) == Some("caption_id"))
            {
                *v = value;
            } else {
                fields.push((R::Str("caption_id".into()), value));
            }
            caption.map(|_| CHECK)
        }
        CHECK => {
            let caption =
                text(get("caption_id")).ok_or_else(|| JobError::new("missing caption ID"))?;
            let xml = client
                .get_request(
                    "captionAsset",
                    "get",
                    &[
                        ("ks", client.ks.clone()),
                        ("captionAssetId", Some(caption.into())),
                    ],
                )
                .await
                .map_err(job_error)?;
            let node = xml
                .as_deref()
                .map(kaltura::node_to_hash)
                .unwrap_or_default();
            if kaltura::get(&node, "status") == Some("2") {
                client
                    .start_session(SessionType::Admin, None)
                    .await
                    .map_err(job_error)?;
                let content = client
                    .caption_asset_contents(caption)
                    .await
                    .map_err(job_error)?
                    .unwrap_or_default();
                if content.trim().is_empty() {
                    return status(env, id, "failed_to_pull").await;
                }
                let locale = kaltura::get(&node, "languageCode").unwrap_or_default();
                // Rails first_or_create returns an unsaved record on validation failure.
                if is_valid_locale(locale)
                    && !looks_like_ttml(&content)
                    && !has_track(env, &mo, None).await?
                {
                    sqlx::query("INSERT INTO media_tracks (user_id,media_object_id,attachment_id,kind,locale,content,webvtt_content,workflow_state,created_at,updated_at)
                        VALUES ($1,$2,$3,'subtitles',$4,$5,$6,'ready',$7,$7)")
                        .bind(mo.user_id).bind(id).bind(mo.attachment_id).bind(locale).bind(&content)
                        .bind(convert_srt_to_wvtt(&content)).bind(env.now()).execute(env.pool).await?;
                }
                return status(env, id, "complete").await;
            }
            None
        }
        _ => return Err(JobError::new("invalid caption method")),
    };
    if let Some(next) = next {
        enqueue(
            env,
            call,
            PerformableMethod::on_object("VideoCaptionService", fields, next),
            None,
        )
        .await
    } else if attempt < 10 {
        let job = PerformableMethod::on_object("VideoCaptionService", fields, &call.method)
            .arg(R::Int(attempt + 1));
        enqueue(env, call, job, Some(attempt)).await
    } else {
        status(
            env,
            id,
            if call.method == CHECK {
                "failed_captions"
            } else {
                "failed_request"
            },
        )
        .await
    }
}
