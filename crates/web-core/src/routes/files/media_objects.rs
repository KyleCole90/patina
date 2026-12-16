//! The part of `routes::files::media_objects` other areas use; the rest is in
//! rust/crates/web-files/src/routes/files/media_objects.rs.

use canvas_db::files_store as fdb;
use canvas_db::media_objects_rows::MediaObjectRow;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Value, json};

use super::{FilePerm, check_attachment_access, viewer_id};
use crate::api;
use crate::api::{Call, Fallback};
use crate::routes::courses::Perm;
use crate::routes::groups_collab::{ContextObj, find_course, find_group};

/// `MediaObject#grants_right?(user, :add_captions | :delete_captions)`.
pub async fn media_object_grants_captions(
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

/// [`kaltura_configured`]'s settings, `with_indifferent_access`.
pub struct KalturaConfig(pub Vec<(String, canvas_core::yaml::Value)>);

impl KalturaConfig {
    /// `config[key]` as JSON (`nil` when missing).
    pub fn json(&self, key: &str) -> Result<serde_json::Value, Fallback> {
        match self.0.iter().find(|(k, _)| k == key) {
            None => Ok(serde_json::Value::Null),
            Some((_, v)) => crate::api::raised::yaml_json_utc(v),
        }
    }

    /// `config.slice(..)` keeps `key`.
    pub fn has_key(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    /// `config[key]` is present and not nil.
    pub fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, v)| k == key && !matches!(v, canvas_core::yaml::Value::Nil))
    }

    /// `"#{config[key]}"`: `to_s` of a string or a number, `""` for nil.
    pub fn interp(&self, key: &str) -> Result<String, Fallback> {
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
    pub fn thumbnail_url(&self, entry: &str, width: i128, height: i128, bgcolor: &str, kind: i128) -> Result<String, Fallback> {
        let clean: String = entry.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        let bgcolor: String = bgcolor.chars().filter(char::is_ascii_hexdigit).collect();
        Ok(format!(
            "https://{}/p/{}/thumbnail/entry_id/{clean}/width/{width}/height/{height}/bgcolor/{bgcolor}/type/{kind}/vid_sec/5",
            self.interp("resource_domain")?,
            self.interp("partner_id")?,
        ))
    }
}

pub async fn kaltura_config(pool: &canvas_db::PgPool) -> Result<Option<KalturaConfig>, Fallback> {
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

/// MediaObject.after_create queues codec discovery. The controller can
/// also request an explicit singleton refresh for a known Kaltura entry.
pub async fn enqueue_details(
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
