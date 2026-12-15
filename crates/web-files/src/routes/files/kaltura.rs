//! `CanvasKaltura::ClientV3` (gems/canvas_kaltura): the Kaltura API v3
//! calls Canvas makes, over plain `Net::HTTP` (no CanvasHttp host checks)
//! inside `Canvas.timeout_protection("kaltura")`. `Rails.cache` is the
//! null store in test mode, so `media_sources` is never cached.

pub use canvas_web_core::routes::files::kaltura::*;

use crate::api::Fallback;

/// File downloads check for an XML manifest before the safe-domain redirect.
pub(super) async fn manifest_download(
    call: &crate::api::Call,
    store: &crate::file_store::LocalStore,
    att: &canvas_db::files_store::AttachmentRow,
) -> Result<Option<String>, Fallback> {
    let Some(entry) = att.media_entry_id.as_deref().filter(|s| !s.is_empty() && *s != "maybe") else {
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(config) = super::kaltura_config(pool).await? else { return Ok(None) };
    if canvas_db::media_objects_rows::find_media_object_by_media_id(pool, entry).await?.is_none() {
        return Ok(None);
    }
    let xml = if let Some(uuid) = &att.instfs_uuid {
        let url = super::instfs_url(call.ctx.app.test_mode, att, uuid, super::InstFsRequest::File { download: false },
            call.ctx.clock.now().timestamp(), 86400, &call.origin, None, None, None, None)?;
        crate::canvas_http::get_with_headers(&url, &[("Range", "bytes=0-4")]).await
            .is_ok_and(|r| r.body == b"<?xml")
    } else if let Some((id, name)) = crate::file_store::resolve_storage_location(pool, att).await? {
        use std::io::Read;
        let mut prefix = [0; 5];
        std::fs::File::open(store.full_filename(id, &name)).and_then(|mut f| f.read_exact(&mut prefix)).is_ok()
            && &prefix == b"<?xml"
    } else { false };
    if !xml { return Ok(None); }
    let mut client = Client::new(&call.ctx, &config)?;
    client.start_session(SessionType::Admin, None).await?;
    let assets = client.flavor_assets(Some(entry)).await?.unwrap_or_default();
    let best = assets.iter().filter(|a| get(a, "status") == Some("2"))
        .min_by_key(|a| std::cmp::Reverse(get(a, "bitrate").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0)));
    let Some(id) = best.and_then(|a| get(a, "id")) else { return Ok(None) };
    Ok(client.download_url(id).await?.map(|mut url| {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("filename=");
        url.push_str(&super::form_pct(att.display_name.as_deref().unwrap_or_default()));
        url
    }))
}
