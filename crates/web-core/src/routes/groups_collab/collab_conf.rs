//! The part of `routes::groups_collab::collab_conf` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/collab_conf.rs.

use std::collections::{HashMap, HashSet};
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store as gdb;
use canvas_db::groups_collab_store::WebConferenceRow;
use serde_json::{Map, Value, json};

use super::feature_enabled;
use crate::api;
use crate::api::{Call, Fallback};

/// The BigBlueButton conferences whose recordings `as_json` fetches: a
/// conference key and `settings[:record]`.
pub fn bbb_recorded(confs: &[WebConferenceRow]) -> Vec<super::bbb::Recorded<'_>> {
    confs
        .iter()
        .filter(|c| c.kind.as_deref() == Some("BigBlueButtonConference"))
        .filter(|c| super::collab_conf_html::yaml_get_bool_pub(c.settings.as_deref(), "record"))
        .filter_map(|c| Some(super::bbb::Recorded { id: c.id, key: c.conference_key.as_deref()?, settings: c.settings.as_deref() }))
        .collect()
}

/// Without a preload, each conference's `recordings` fetches its own.
pub async fn fetch_each_recordings(call: &Call, confs: &[WebConferenceRow]) -> Result<HashMap<i64, Vec<Value>>, Fallback> {
    let mut loaded = HashMap::new();
    let recorded = bbb_recorded(confs);
    if !recorded.is_empty() {
        let bbb = super::bbb::Bbb::load(&call.ctx).await?;
        for r in &recorded {
            loaded.insert(r.id, bbb.fetch_recordings(call.ctx.app.db.default_pool(), call.ctx.app.test_mode, r).await?);
        }
    }
    Ok(loaded)
}

pub async fn render_conferences_json(
    call: &Call,
    confs: &[WebConferenceRow],
    lti_placement: bool,
    recordings: &HashMap<i64, Vec<Value>>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ids: Vec<i64> = confs.iter().map(|c| c.id).collect();
    let on_calendar: HashSet<i64> = gdb::active_calendar_conference_ids(pool, &ids).await?.into_iter().collect();
    // `invitee_ids`, `attendee_ids`: each association's own join
    let mut users_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut invitees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut attendees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    // `user_ids`: the participants' physical order
    for p in gdb::list_conference_participants(pool, &ids).await? {
        users_map.entry(p.web_conference_id).or_default().push(p.user_id);
    }
    for &id in &ids {
        invitees_map.insert(id, gdb::conference_user_ids(pool, id, Some("invitee"), false).await?);
        attendees_map.insert(id, gdb::conference_user_ids(pool, id, Some("attendee"), false).await?);
    }

    let mut out = Vec::with_capacity(confs.len());
    for c in confs {
        // BigBlueButton / Wimba may define `user_setting_fields` or `admin_settings_url`;
        // Wimba has no user_setting_fields and no admin_settings_url.
        let has_advanced = matches!(c.conference_type.as_deref(), Some("Wimba" | "AdobeConnect"));
        let long_running = c.duration.is_none();
        let mut m = Map::new();
        m.insert("id".into(), json!(c.id));
        m.insert("title".into(), json!(c.title));
        m.insert("conference_type".into(), json!(c.conference_type));
        m.insert("description".into(), json!(c.description));
        m.insert("duration".into(), json!(c.duration.map(|d| d as i64)));
        m.insert("ended_at".into(), canvas_serializers::time(c.ended_at));
        m.insert("started_at".into(), canvas_serializers::time(c.started_at));
        m.insert("conference_key".into(), json!(c.conference_key));
        m.insert("context_type".into(), json!(c.context_type));
        m.insert("context_id".into(), json!(c.context_id));
        m.insert("start_at".into(), canvas_serializers::time(c.start_at));
        m.insert("end_at".into(), canvas_serializers::time(c.end_at));
        m.insert("has_advanced_settings".into(), Value::Bool(has_advanced));
        m.insert("has_calendar_event".into(), json!(i64::from(on_calendar.contains(&c.id))));
        m.insert("long_running".into(), Value::Bool(long_running));
        let user_settings = if c.conference_type.as_deref() == Some("BigBlueButton") {
            super::collab_conf_html::bbb_user_settings_json_pub(c.settings.as_deref())
        } else {
            json!({})
        };
        m.insert("user_settings".into(), user_settings);
        let raw = recordings.get(&c.id).map_or(&[][..], Vec::as_slice);
        m.insert("recordings".into(), Value::Array(super::bbb::live_recordings(raw)?));
        let url_prefix = match c.context_type.as_str() {
            "Course" => format!("/courses/{}/conferences/{}", c.context_id, c.id),
            "Group" => format!("/groups/{}/conferences/{}", c.context_id, c.id),
            "Account" => format!("/accounts/{}/conferences/{}", c.context_id, c.id),
            other => return Err(Fallback::raised("NameError", format!("uninitialized constant {other}"))),
        };
        m.insert("url".into(), Value::String(url_prefix));
        m.insert("join_url".into(), Value::Null);
        if lti_placement {
            let settings = c.settings.as_deref().map(api::raised::yaml).transpose()?;
            let lti = settings.as_ref().and_then(|s| s.get("lti_settings"))
                .map(api::raised::yaml_json_utc).transpose()?.unwrap_or(Value::Null);
            m.insert("lti_settings".into(), lti);
        }
        let u = users_map.get(&c.id).cloned().unwrap_or_default();
        let inv = invitees_map.get(&c.id).cloned().unwrap_or_default();
        let att = attendees_map.get(&c.id).cloned().unwrap_or_default();
        m.insert("users".into(), json!(u));
        m.insert("invitees".into(), json!(inv));
        m.insert("attendees".into(), json!(att));
        out.push(Value::Object(m));
    }
    Ok(out)
}

/// `Api::V1::Conferences#api_conference_json` for conferences that calendar
/// events point at (`has_calendar_event` is 1), keyed by id. A conference
/// whose plugin is disabled is left out; one whose JSON would ask its plugin's
/// service (BigBlueButton recordings) goes to Rails.
pub async fn calendar_event_conferences_json(
    call: &Call,
    ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let rows = canvas_db::calendar_rows::web_conferences_by_ids(pool, ids).await?;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let placement = feature_enabled(call, ContextRef::Account(site_admin), "conference_selection_lti_placement").await?;
    let mut enabled = Vec::new();
    for c in rows {
        // web_conference_plugin_enabled?: `PluginSetting.find_by_name(type.underscore)&.disabled` is falsy
        let Some(kind) = c.conference_type.as_deref() else {
            return Err(Fallback::nil_method("underscore"));
        };
        let plugin = crate::inflector::underscore(kind);
        if canvas_db::calendar_rows::plugin_setting_disabled(pool, &plugin).await? != Some(true) {
            enabled.push(c);
        }
    }
    let loaded = fetch_each_recordings(call, &enabled).await?;
    let rendered = render_conferences_json(call, &enabled, placement, &loaded).await?;
    Ok(enabled
        .iter()
        .zip(rendered)
        .map(|(c, mut v)| {
            v["has_calendar_event"] = json!(1);
            (c.id, v)
        })
        .collect())
}
