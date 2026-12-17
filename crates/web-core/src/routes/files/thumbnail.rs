//! Attachment#after_attachment_saved creates the standard thumbnail inline
//! locally, and schedules create_thumbnail_size(:thumb) in production.
use crate::{
    api::Fallback,
    file_store::{self, LocalStore},
};
use canvas_db::files_store::AttachmentRow;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue};
use chrono::NaiveDateTime;

pub async fn create(
    ctx: &crate::ctx::Ctx,
    store: &LocalStore,
    att: &AttachmentRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let mime = att.content_type.as_deref().unwrap_or_default();
    // attachment_fu's recognized image types. Use explicit ImageMagick
    // coders so an uploaded filename cannot select a different reader.
    let (input, output) = match mime {
        "image/png" | "image/x-png" | "application/png" | "application/x-png" => ("png", "png"),
        "image/gif" | "image/gi_" => ("gif", "png"),
        "image/webp" => ("webp", "webp"),
        "image/jpeg"
        | "image/pjpeg"
        | "image/jpg"
        | "image/jp_"
        | "application/jpg"
        | "application/x-jpg"
        | "image/pipeg"
        | "image/vnd.swiftview-jpeg"
        | "image/x-citrix-pjpeg" => ("jpeg", "jpeg"),
        "image/x-ms-bmp"
        | "image/bmp"
        | "image/x-bmp"
        | "image/x-bitmap"
        | "image/x-xbitmap"
        | "image/x-win-bitmap"
        | "image/x-windows-bmp"
        | "image/ms-bmp"
        | "application/bmp"
        | "application/x-bmp"
        | "application/x-win-bitmap"
        | "application/preview" => ("bmp", "bmp"),
        _ => return Ok(()),
    };
    let pool = ctx.app.db.default_pool();
    if !ctx.app.test_mode {
        let shard = canvas_db::default_shard_id(pool).await?;
        let id = canvas_db::shards::global_id(shard, att.id);
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("Attachment", att.id, "create_thumbnail_size")
                .args(vec![RubyValue::Symbol("thumb".into())]),
        );
        let opts = RubyOptions {
            shard_id: ruby::shard_id_from_default(shard),
            singleton: Some(format!("attachment_thumbnail_{id}_thumb")),
            ..Default::default()
        };
        let mut conn = pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        return Ok(());
    }
    let limit = canvas_db::settings::get(pool, "thumbnail_max_image_size_pixels")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000_000i64);
    let Some(filename) = att.filename.as_deref() else {
        return Ok(());
    };
    let path = store.full_filename(att.id, filename);
    let result = tokio::task::spawn_blocking(move || {
        use std::process::{Command, Stdio};
        let source = format!("{input}:{}[0]", path.display());
        let dimensions = Command::new("identify")
            .args(["-ping", "-format", "%w %h", &source])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        let (w, h) = dimensions_of(&dimensions.stdout)?;
        if i64::from(w) * i64::from(h) > limit {
            return None;
        }
        let resized = Command::new("convert")
            .args([
                "-limit",
                "area",
                "100MB",
                "-limit",
                "disk",
                "1000MB",
                &source,
                "-resize",
                "128x128",
                "-write",
                &format!("{output}:-"),
                "-format",
                r"\n%w %h",
                "info:",
            ])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !resized.status.success() {
            return None;
        }
        // -write emits the image, then info: appends a single line
        // with the resized dimensions. Image bytes can contain newlines.
        let mut bytes = resized.stdout;
        let n = bytes.iter().rposition(|b| *b == b'\n')?;
        let (w, h) = dimensions_of(&bytes[n + 1..])?;
        bytes.truncate(n);
        Some((w, h, bytes))
    })
    .await
    .map_err(Fallback::after_write)?;
    // create_thumbnail_size rescues ThumbnailError (invalid or oversized image).
    let Some((width, height, bytes)) = result else {
        return Ok(());
    };
    let (stem, suffix) = filename
        .rsplit_once('.')
        .filter(|(_, ext)| {
            !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .map_or((filename, ""), |(base, _)| (base, &filename[base.len()..]));
    let name = file_store::truncate_filename(&format!("{stem}_thumb{suffix}"), 255);
    store
        .write(att.id, &name, &bytes)
        .map_err(Fallback::after_write)?;
    canvas_db::discussions_uploads::save_thumbnail(
        pool,
        att,
        &name,
        width,
        height,
        bytes.len() as i64,
        &file_store::generate_uuid(),
        now,
    )
    .await?;
    Ok(())
}

pub fn dimensions_of(bytes: &[u8]) -> Option<(i32, i32)> {
    let (w, h) = std::str::from_utf8(bytes).ok()?.split_once(' ')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}
