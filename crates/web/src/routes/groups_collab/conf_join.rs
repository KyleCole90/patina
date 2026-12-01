//! `ConferencesController#join` for a BigBlueButton conference the viewer may
//! initiate: `add_attendee` (and `restart` if it ended), then `craft_url`,
//! whose `initiate_conference` asks BigBlueButton to `create` the meeting.
//! Rails redirects to the signed `join` URL when BigBlueButton answers
//! SUCCESS, else back to the course with a flash error. The asset access is
//! logged either way. Everything that could send the request to Rails is
//! decided before the first write.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::conference_join_rows::{self as jdb, ConferenceTimes};
use canvas_db::groups_collab_store as gdb;
use chrono::{Duration, NaiveDateTime};

use super::bbb::{self, Bbb};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Req, Shell};

pub async fn course_join(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| join(req, course_id, conf_id, headers)).await
}

/// `BigBlueButtonConference.user_setting_fields`: name and `type: :boolean`.
const BBB_FIELDS: &[(&str, bool)] = &[
    ("record", true),
    ("scheduled_date", false),
    ("create_time", false),
    ("share_webcam", true),
    ("share_microphone", true),
    ("send_public_chat", true),
    ("send_private_chat", true),
    ("enable_waiting_room", true),
    ("share_other_webcams", true),
];

fn sym(s: &str) -> RubyValue {
    RubyValue::Symbol(s.to_string())
}

/// Ruby truthiness.
fn truthy(v: Option<&RubyValue>) -> bool {
    !matches!(v, None | Some(RubyValue::Nil | RubyValue::Bool(false)))
}

/// `to_param.to_s` of a settings value in `to_query`.
fn param(v: Option<&RubyValue>) -> Result<String, Fallback> {
    Ok(match v {
        None | Some(RubyValue::Nil) => String::new(),
        Some(RubyValue::Str(s) | RubyValue::Symbol(s)) => s.clone(),
        Some(RubyValue::Bool(b)) => b.to_string(),
        Some(RubyValue::Int(n)) => n.to_string(),
        Some(_) => return Err(Fallback("conference join settings value")),
    })
}

/// The conference's `settings` hash.
struct Settings(Vec<(RubyValue, RubyValue)>);

impl Settings {
    fn decode(raw: Option<&str>) -> Result<Settings, Fallback> {
        let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else { return Ok(Settings(vec![])) };
        match yaml::decode(raw).map(RubyValue::from).map_err(|_| Fallback("web_conference settings yaml"))? {
            RubyValue::Hash(e) => Ok(Settings(e)),
            RubyValue::Nil => Ok(Settings(vec![])),
            _ => Err(Fallback("web_conference settings shape")),
        }
    }
    fn get(&self, key: &str) -> Option<&RubyValue> {
        let k = sym(key);
        self.0.iter().find(|(x, _)| *x == k).map(|(_, v)| v)
    }
    fn set(&mut self, key: &str, v: RubyValue) {
        let k = sym(key);
        match self.0.iter_mut().find(|(x, _)| *x == k) {
            Some(e) => e.1 = v,
            None => self.0.push((k, v)),
        }
    }
    /// `merge_user_settings` on a loaded BigBlueButtonConference: its
    /// `user_settings` (read from `settings`) is never empty, so each field is
    /// recast, the booleans with `cast_setting`.
    fn merge_user_settings(&mut self) {
        for (name, boolean) in BBB_FIELDS {
            let v = self.get(name).cloned().unwrap_or(RubyValue::Nil);
            let v = if *boolean {
                let text = match &v {
                    RubyValue::Str(s) | RubyValue::Symbol(s) => s.clone(),
                    RubyValue::Bool(b) => b.to_string(),
                    RubyValue::Int(n) => n.to_string(),
                    _ => String::new(),
                };
                RubyValue::Bool(matches!(text.as_str(), "1" | "on" | "true"))
            } else {
                v
            };
            self.set(name, v);
        }
    }
    fn encode(&self) -> String {
        yaml::encode_ruby(&RubyValue::Hash(self.0.clone()))
    }
}

/// The conference as `join` changes it.
struct Conf {
    id: i64,
    duration: Option<f64>,
    saved: ConferenceTimes,
    cur: ConferenceTimes,
    settings: Settings,
}

impl Conf {
    /// `save`: `infer_conference_details`, `merge_user_settings`, the UPDATE when
    /// a column changed, and `touch_context` (an after_save, so always).
    async fn save(&mut self, tx: &mut canvas_db::PgConnection, course_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
        let c = &mut self.cur;
        c.start_at = c.start_at.or(c.started_at);
        c.end_at = c.end_at.or(c.ended_at);
        if let (None, Some(s), Some(d)) = (c.end_at, c.start_at, self.duration) {
            c.end_at = Some(s + Duration::nanoseconds((d * 60e9) as i64));
        }
        if let (Some(s), Some(e)) = (c.started_at, c.ended_at)
            && e < s
        {
            c.ended_at = Some(s);
        }
        self.settings.merge_user_settings();
        let encoded = self.settings.encode();
        // a serialized column is written when its YAML changes
        if self.saved.settings.as_deref().map(str::trim_end) != Some(encoded.trim_end()) {
            c.settings = Some(encoded);
        }
        if *c != self.saved {
            jdb::update_conference(tx, self.id, c, now).await?;
            self.saved = c.clone();
        }
        gdb::touch_context(tx, "Course", course_id, now).await?;
        Ok(())
    }
}

/// `chars.sample` 8 times from `a-z0-9`.
fn random_key() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| CHARS[(*b as usize) % CHARS.len()] as char).collect()
}

async fn join(req: Req, raw_course: String, raw_conf: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let cid: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let conf_id: i64 = raw_conf.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("conferences student view"));
    }
    let pool = req.ctx.app.db.default_pool();
    let plugins = gdb::enabled_conference_plugins(pool).await?;
    if plugins.is_empty() {
        return Err(Fallback("conferences require_config redirect"));
    }
    let extra = &[
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    let Some(row) = gdb::find_context_conference(pool, "Course", cid, conf_id).await? else {
        return Err(Fallback("conference not found"));
    };
    let me = shell.user.id;
    let my_type = jdb::participant_type(pool, row.id, me).await?;
    let cc = ctx.can("create_conferences");
    let can_join = (my_type.is_some() && ctx.can("read"))
        || (cc
            && (ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")));
    if !can_join {
        return Err(Fallback("conference join unauthorized"));
    }
    // `valid_config?`
    if row.kind.as_deref() != Some("BigBlueButtonConference") || !plugins.iter().any(|p| p.name == "big_blue_button") {
        return Err(Fallback("conference join plugin"));
    }
    let author = row.user_id == Some(me);
    if !(cc && (author || ctx.can("manage_course_content_add"))) {
        // `:resume` and `active?(force_check: true)` ask BigBlueButton first
        return Err(Fallback("conference join without :initiate"));
    }
    // `recording_ready_user` asks the author's rights
    if !author {
        return Err(Fallback("conference join by another initiator"));
    }
    if shell.user.pronouns.is_some() {
        return Err(Fallback("conference join userdataPronouns"));
    }
    let bbb = Bbb::load(pool, &req.ctx.app.encryption_keys).await?;
    if truthy(Some(&bbb.config_value("send_avatar"))) {
        return Err(Fallback("conference join avatarURL"));
    }
    let new_participant = my_type.is_none();
    if new_participant && gdb::notification_exists(pool, "Web Conference Invitation").await? {
        return Err(Fallback("conference join invitation notification"));
    }
    let cookie_key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("flash redirect without cookie key"))?;
    let email = canvas_db::users::email(pool, me).await?;
    let membership = gdb::user_course_membership_type(pool, cid, me).await?;

    let now = req.ctx.clock.now_naive();
    let saved = ConferenceTimes {
        started_at: row.started_at,
        start_at: row.start_at,
        end_at: row.end_at,
        ended_at: row.ended_at,
        conference_key: row.conference_key.clone(),
        settings: row.settings.clone(),
    };
    let mut conf = Conf {
        id: row.id,
        duration: row.duration,
        cur: saved.clone(),
        saved,
        settings: Settings::decode(row.settings.as_deref())?,
    };

    // `add_attendee`: the row keeps `initiator`; anyone attending starts it
    let mut tx = pool.begin().await?;
    let ptype = if my_type.as_ref().is_some_and(|t| t.as_deref() == Some("initiator")) { "initiator" } else { "attendee" };
    gdb::upsert_conference_participant(&mut tx, row.id, me, ptype, ctx.course.root_account_id, now).await?;
    conf.cur.started_at = conf.cur.started_at.or(Some(now));
    conf.save(&mut tx, cid, now).await?;
    // `restart if ended_at`
    if conf.cur.ended_at.is_some() {
        let c = &mut conf.cur;
        c.start_at = c.start_at.or(Some(now));
        c.end_at = conf.duration.zip(c.start_at).map(|(d, s)| s + Duration::nanoseconds((d * 60e9) as i64));
        c.started_at = c.started_at.or(c.start_at);
        c.ended_at = None;
        conf.save(&mut tx, cid, now).await?;
    }
    tx.commit().await?;

    // `initiate_conference`: a key and passwords for a new meeting
    let s = &mut conf.settings;
    if conf.cur.conference_key.is_none() {
        // `feed_code`: `uuid || id`
        let uuid = jdb::conference_uuid(pool, row.id).await?.unwrap_or_else(|| row.id.to_string());
        let key: String =
            format!("instructure_web_conference_{uuid}").chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
        conf.cur.conference_key = Some(key);
        let user_key = random_key();
        s.set("user_key", RubyValue::Str(user_key.clone()));
        let mut admin_key = random_key();
        while admin_key == user_key {
            admin_key = random_key();
        }
        s.set("admin_key", RubyValue::Str(admin_key));
    }
    if truthy(s.get("record")) {
        s.set("record", bbb.config_value("recording_enabled"));
    }
    if !truthy(s.get("domain")) {
        s.set("domain", bbb.config_value("domain"));
    }
    let return_url = match s.get("default_return_url") {
        Some(v) if truthy(Some(v)) => param(Some(v))?,
        _ => "http://www.instructure.com".to_string(),
    };
    let ready_user = if cc { format!("{} <{}>", shell.user.name.as_deref().unwrap_or(""), email.as_deref().unwrap_or("")) } else { String::new() };
    let ready_url = format!("http://{}/api/v1/courses/{cid}/conferences/{}/recording_ready", shell.default_host, row.id);
    let flag = |key: &str| (if truthy(s.get(key)) { "false" } else { "true" }).to_string();
    let key = conf.cur.conference_key.clone().unwrap_or_default();
    let params: Vec<(&str, String)> = vec![
        ("meetingID", key.clone()),
        ("name", row.title.clone()),
        ("voiceBridge", format!("{:020}", shell.shard * 10_000_000_000_000 + row.id)),
        ("attendeePW", param(s.get("user_key"))?),
        ("moderatorPW", param(s.get("admin_key"))?),
        ("logoutURL", return_url),
        ("record", truthy(s.get("record")).to_string()),
        ("meta_canvas-recording-ready-user", ready_user),
        ("meta_canvas-recording-ready-url", ready_url),
        ("bbbCanvasCourseName", ctx.course.name.clone().unwrap_or_default()),
        ("bbbCanvasCourseCode", ctx.course.course_code.clone().unwrap_or_default()),
        ("lockSettingsDisableCam", flag("share_webcam")),
        ("lockSettingsDisableMic", flag("share_microphone")),
        ("lockSettingsDisablePublicChat", flag("send_public_chat")),
        ("lockSettingsDisablePrivateChat", flag("send_private_chat")),
        ("guestPolicy", (if truthy(s.get("enable_waiting_room")) { "ASK_MODERATOR" } else { "ALWAYS_ACCEPT" }).to_string()),
        ("webcamsOnlyForModerator", flag("share_other_webcams")),
    ];
    let pairs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let use_fallback = bbb.uses_fallback(Some(&s.encode()));
    let answer = bbb.request(pool, req.ctx.app.test_mode, "create", &pairs, use_fallback).await?;

    let res = match answer {
        Some(xml) => {
            // `settings[:create_time] = response[:createTime]; save`, then `touch`
            let create_time = bbb::top_level_text(&xml, "createTime");
            conf.settings.set("create_time", create_time.map_or(RubyValue::Nil, RubyValue::Str));
            let mut tx = pool.begin().await?;
            conf.save(&mut tx, cid, now).await?;
            tx.commit().await?;
            jdb::touch_conference(pool, row.id, now).await?;
            // `admin_join_url`: always the current config
            let s = &conf.settings;
            let user_id = me.to_string();
            let password = param(s.get("admin_key"))?;
            let create_time = param(s.get("create_time"))?;
            let join = [
                ("fullName", shell.user.short_name()),
                ("meetingID", key.as_str()),
                ("password", password.as_str()),
                ("userID", user_id.as_str()),
                ("createTime", create_time.as_str()),
            ];
            match bbb.generate_request("join", &join, false) {
                Some(url) => crate::routes::modules::redirect_302(&url, true)?,
                None => return Err(Fallback("BigBlueButton join without a config")),
            }
        }
        None => flash_redirect(&req, cookie_key, &headers, &format!("{}/courses/{cid}", shell.base_url), "There was an error joining the conference")?,
    };

    // `log_asset_access(@conference, "conferences", "conferences", "participate")`
    canvas_db::discussions_store::log_asset_participate(
        pool,
        me,
        "Course",
        cid,
        ctx.course.root_account_id,
        &format!("web_conference_{}", row.id),
        "conferences",
        "conferences",
        Some(&row.title),
        membership.as_deref(),
        now,
    )
    .await?;
    Ok(res)
}

/// `flash[:error] = message; redirect_to location`.
fn flash_redirect(
    req: &Req,
    key: &canvas_core::cookie::CookieKey,
    headers: &axum::http::HeaderMap,
    location: &str,
    message: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = SessionVal::Str(message.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![("discard", SessionVal::Array(Vec::new())), ("flashes", marshal_hash(vec![("error", msg)]))]),
    );
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(location, true)?;
    res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
    Ok(res)
}
