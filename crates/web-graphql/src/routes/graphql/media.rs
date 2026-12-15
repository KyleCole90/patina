//! MediaObjectLoader and the inbox and submission comment fragments.
use std::collections::HashMap;

use canvas_db::{graphql_grading, media_objects_rows};
use serde_json::{Value, json};

use super::{GqlRequest, helpers::encode_relay_id, ops_grading::omit_typenames};
use crate::api::Fallback;
use crate::routes::files::{kaltura, kaltura_config, media_object_grants_captions};

#[derive(Clone, Copy)]
pub(super) enum Fragment {
    Inbox,
    Submission,
}

pub(super) async fn load(
    req: &GqlRequest,
    ids: &[String],
    fragment: Fragment,
    apollo: bool,
) -> Result<HashMap<String, Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut objects = media_objects_rows::list_media_objects_by_media_ids(pool, ids, None, "id", false).await?;
    // MediaObjectLoader only indexes current media ids, unlike by_media_id.
    objects.retain(|mo| ids.contains(&mo.media_id));
    let mut result = HashMap::new();
    if objects.is_empty() {
        return Ok(result);
    }
    let cfg = kaltura_config(pool).await?.ok_or_else(|| {
        Fallback::raised("NoMethodError", "undefined method '[]' for nil".into())
    })?;
    let object_ids: Vec<_> = objects.iter().map(|mo| mo.id).collect();
    let tracks = graphql_grading::media_tracks_for_objects(pool, &object_ids).await?;
    for mo in objects {
        let mut client = kaltura::Client::new(&req.call.ctx, &cfg)?;
        let sources = client.media_sources(Some(&mo.media_id)).await?;
        let sources: Vec<_> = sources.iter().map(|s| {
            let field = |name| kaltura::get(s, name);
            match fragment {
                Fragment::Inbox => json!({
                    "type": field("content_type"), "src": field("url"), "height": field("height"),
                    "width": field("width"), "bitrate": field("bitrate"), "__typename": "MediaSource"
                }),
                Fragment::Submission => json!({
                    "height": field("height"), "src": field("url"), "type": field("content_type"),
                    "width": field("width"), "__typename": "MediaSource"
                }),
            }
        }).collect();
        let tracks: Vec<_> = tracks.iter()
            .filter(|t| t.media_object_id == mo.id && (t.attachment_id.is_none() || t.attachment_id == mo.attachment_id))
            .map(|t| match fragment {
                Fragment::Inbox => json!({"_id": t.id.to_string(), "content": t.content, "locale": t.locale,
                    "kind": t.kind, "__typename": "MediaTrack"}),
                Fragment::Submission => json!({"_id": t.id.to_string(), "locale": t.locale, "content": t.content,
                    "kind": t.kind, "__typename": "MediaTrack"}),
            }).collect();
        let id = encode_relay_id("MediaObject", &mo.media_id);
        let mut value = match fragment {
            Fragment::Inbox => {
                let captions = media_object_grants_captions(&req.call, &mo, "add_captions").await?;
                json!({"_id": mo.media_id, "id": id, "title": mo.title, "canAddCaptions": captions,
                    "mediaSources": sources, "mediaTracks": tracks, "__typename": "MediaObject"})
            }
            Fragment::Submission => {
                let kind = mo.media_type.as_deref().filter(|t| matches!(*t, "audio" | "video"));
                json!({"id": id, "_id": mo.media_id, "mediaSources": sources, "mediaTracks": tracks,
                    "mediaType": kind, "title": mo.title, "__typename": "MediaObject"})
            }
        };
        if !apollo {
            omit_typenames(&mut value);
        }
        result.insert(mo.media_id, value);
    }
    Ok(result)
}

pub(super) async fn one(
    req: &GqlRequest,
    id: Option<&String>,
    fragment: Fragment,
    apollo: bool,
) -> Result<Value, Fallback> {
    let Some(id) = id else { return Ok(Value::Null) };
    Ok(load(req, std::slice::from_ref(id), fragment, apollo).await?.remove(id).unwrap_or_default())
}
