//! The part of `routes::groups_collab::conf_join` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/conf_join.rs.

use canvas_core::yaml::{self, RubyValue};
use canvas_db::conference_join_rows::{self as jdb, ConferenceTimes};
use canvas_db::groups_collab_store as gdb;
use chrono::{Duration, NaiveDateTime};

use super::bbb::{self, Bbb};
use super::wimba::Wimba;
use crate::api::Fallback;

pub fn sym(s: &str) -> RubyValue {
    RubyValue::Symbol(s.to_string())
}

/// The conference's `settings` hash.
pub struct Settings(pub Vec<(RubyValue, RubyValue)>);

impl Settings {
    pub fn decode(raw: Option<&str>) -> Result<Settings, Fallback> {
        super::conf_writes::decode_settings(raw).map(Settings)
    }
    pub fn get(&self, key: &str) -> Option<&RubyValue> {
        let k = sym(key);
        self.0.iter().find(|(x, _)| *x == k).map(|(_, v)| v)
    }
    pub fn set(&mut self, key: &str, v: RubyValue) {
        let k = sym(key);
        match self.0.iter_mut().find(|(x, _)| *x == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k, v)),
        }
    }
    /// `merge_user_settings` on a loaded BigBlueButtonConference: its
    /// `user_settings` (read from `settings`) is never empty, so each field is
    /// recast, the booleans with `cast_setting`.
    pub fn merge_user_settings(&mut self) {
        super::conf_writes::merge_bbb_settings(&mut self.0, None);
    }
    pub fn encode(&self) -> String {
        yaml::encode_ruby(&RubyValue::Hash(self.0.clone()))
    }
}

/// What `active?` reads of a loaded conference.
pub struct ConfRef<'a> {
    pub id: i64,
    pub kind: Option<&'a str>,
    pub context_type: &'a str,
    pub context_id: i64,
    pub duration: Option<f64>,
    pub times: ConferenceTimes,
}

impl<'a> From<&'a gdb::WebConferenceRow> for ConfRef<'a> {
    fn from(c: &'a gdb::WebConferenceRow) -> Self {
        ConfRef {
            id: c.id,
            kind: c.kind.as_deref(),
            context_type: &c.context_type,
            context_id: c.context_id,
            duration: c.duration,
            times: ConferenceTimes {
                started_at: c.started_at,
                start_at: c.start_at,
                end_at: c.end_at,
                ended_at: c.ended_at,
                conference_key: c.conference_key.clone(),
                settings: c.settings.clone(),
            },
        }
    }
}

impl<'a> From<&'a canvas_db::conference_extra_rows::ConferenceFullRow> for ConfRef<'a> {
    fn from(c: &'a canvas_db::conference_extra_rows::ConferenceFullRow) -> Self {
        ConfRef {
            id: c.id,
            kind: c.kind.as_deref(),
            context_type: &c.context_type,
            context_id: c.context_id,
            duration: c.duration,
            times: ConferenceTimes {
                started_at: c.started_at,
                start_at: c.start_at,
                end_at: c.end_at,
                ended_at: c.ended_at,
                conference_key: c.conference_key.clone(),
                settings: c.settings.clone(),
            },
        }
    }
}

/// The conference as `join` and `active?` change it.
pub struct Conf {
    pub id: i64,
    pub duration: Option<f64>,
    pub saved: ConferenceTimes,
    pub cur: ConferenceTimes,
    pub settings: Settings,
    /// Only BigBlueButton has `user_setting_fields` for `merge_user_settings`.
    pub bbb: bool,
}

impl Conf {
    pub fn from_ref(c: &ConfRef) -> Result<Conf, Fallback> {
        Ok(Conf {
            id: c.id,
            duration: c.duration,
            cur: c.times.clone(),
            saved: c.times.clone(),
            settings: Settings::decode(c.times.settings.as_deref())?,
            bbb: c.kind == Some("BigBlueButtonConference"),
        })
    }

    /// `save`: `infer_conference_details`, `merge_user_settings`, the UPDATE when
    /// a column changed, and `touch_context` (an after_save, so always).
    pub fn set_conference_key(&mut self, key: String) {
        self.cur.conference_key = Some(key);
    }

    pub async fn save(&mut self, tx: &mut canvas_db::PgConnection, ctx_type: &str, ctx_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
        let c = &mut self.cur;
        c.start_at = c.start_at.or(c.started_at.map(Into::into));
        c.end_at = c.end_at.or(c.ended_at.map(Into::into));
        if let (None, Some(s), Some(d)) = (c.end_at, c.start_at, self.duration) {
            c.end_at = s.checked_add_nanos((d * 60e9) as i128);
        }
        if let (Some(s), Some(e)) = (c.started_at, c.ended_at)
            && e < s
        {
            c.ended_at = Some(s);
        }
        if self.bbb {
            self.settings.merge_user_settings();
        }
        // a serialized column is written when its YAML changes; only BBB's
        // save reads a NULL `settings` (initializing it to `{}`)
        if self.bbb || self.saved.settings.is_some() {
            let encoded = self.settings.encode();
            if self.saved.settings.as_deref().map(str::trim_end) != Some(encoded.trim_end()) {
                c.settings = Some(encoded);
            }
        }
        if *c != self.saved {
            jdb::update_conference(tx, self.id, c, now).await?;
            self.saved = c.clone();
        }
        gdb::touch_context(tx, ctx_type, ctx_id, now).await?;
        Ok(())
    }
}

/// Where `conference_status` comes from.
#[derive(Clone, Copy)]
pub enum Status<'a> {
    /// BigBlueButton's `isMeetingRunning`, and `end` on `close`.
    Bbb(&'a Bbb),
    /// Wimba's `statusClass`, asked only when `active?` gets that far.
    Wimba(&'a Wimba),
    /// A status the caller already has (WebConference's default `:active`).
    Known(bool),
}

/// `WebConference#active?(force_check:, allow_check: true)`.
#[allow(clippy::too_many_arguments)]
pub async fn check_active(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    status: Status<'_>,
    conf: &mut Conf,
    ctx_type: &str,
    ctx_id: i64,
    now: NaiveDateTime,
    force_check: bool,
    conference_active: &mut Option<bool>,
) -> Result<bool, Fallback> {
    if !force_check {
        if conf.cur.ended_at.is_some_and(|e| now > e) {
            return Ok(false);
        }
        if conf.cur.start_at.is_some_and(|s| conf.cur.end_at.is_none_or(|e| s < now.into() && e > now.into())) {
            return Ok(true);
        }
        if conf.cur.ended_at.is_some_and(|e| now < e) {
            return Ok(true);
        }
        if let Some(cached) = *conference_active {
            return Ok(cached);
        }
    }
    let key = conf.cur.conference_key.as_deref().unwrap_or("");
    let running = match status {
        Status::Bbb(bbb) => {
            let use_fb = bbb.uses_fallback(conf.cur.settings.as_deref());
            bbb.request(pool, test_mode, "isMeetingRunning", &[("meetingID", key)], use_fb)
                .await?
                .is_some_and(|res| res.get("running").and_then(|v| v.as_str()) == Some("true"))
        }
        Status::Wimba(w) => w.conference_status(pool, test_mode, conf.id).await?,
        Status::Known(active) => active,
    };
    *conference_active = Some(running);
    if running && conf.cur.end_at.is_none() && conf.duration.is_some() {
        let start = conf.cur.start_at.unwrap_or(now.into());
        conf.cur.start_at = Some(start);
        let base = start.min(now.into());
        conf.cur.end_at = base.checked_add_nanos((conf.duration.unwrap() * 60e9) as i128);
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    } else if running && conf.cur.end_at.is_some_and(|e| e < (now - Duration::minutes(15)).into()) && conf.cur.ended_at.is_none() {
        conf.cur.ended_at = Some(now);
        conf.cur.start_at = conf.cur.start_at.or(conf.cur.started_at.map(Into::into));
        conf.cur.end_at = conf.cur.end_at.or(conf.cur.ended_at.map(Into::into));
        *conference_active = Some(false);
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    } else if !running && conf.cur.started_at.is_some() && conf.cur.end_at.is_some_and(|e| e < now.into()) && conf.cur.ended_at.is_none() {
        // `BigBlueButtonConference#close`: `end_meeting` then `super`
        if let Status::Bbb(bbb) = status {
            let admin_pw = conf.settings.get("admin_key").cloned().unwrap_or(RubyValue::Nil);
            let use_fb = bbb.uses_fallback(conf.cur.settings.as_deref());
            let end = [("meetingID", RubyValue::Str(key.to_string())), ("password", admin_pw)];
            let _ = bbb.request_values(pool, test_mode, "end", &end, use_fb).await?;
        }
        conf.cur.ended_at = Some(now);
        conf.cur.start_at = conf.cur.start_at.or(conf.cur.started_at.map(Into::into));
        conf.cur.end_at = conf.cur.end_at.or(conf.cur.ended_at.map(Into::into));
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    }
    Ok(conference_active.unwrap_or(false))
}

