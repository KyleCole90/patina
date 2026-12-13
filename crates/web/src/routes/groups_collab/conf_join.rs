//! `ConferencesController#join`: `valid_config?`, the `active?` checks,
//! `add_attendee` (and `restart` if it ended), then `craft_url` for the
//! conference's class: BigBlueButton `create` and a signed `join` URL,
//! Wimba `createClass` and a launcher URL, and LtiConference's
//! ArgumentError that the action's `rescue` captures. A `nil` URL goes back
//! to the context with a flash error. The asset access is logged either way.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::conference_join_rows::{self as jdb, ConferenceTimes};
use canvas_db::groups_collab_store as gdb;
use chrono::{Duration, NaiveDateTime};

use super::bbb::{self, Bbb};
use super::wimba::{Wimba, WimbaUser, wimba_id};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, GroupShell, Page, Req, Shell};

pub async fn course_join(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let original = parts.clone();
    let is_post = parts.method == axum::http::Method::POST;
    let req = Request::from_parts(parts, body);
    page::serve_csrf_exempt(app, req, move |req| join(req, true, is_post, course_id, conf_id, original)).await
}

pub async fn group_join(
    State(app): State<AppState>,
    Path((group_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let original = parts.clone();
    let is_post = parts.method == axum::http::Method::POST;
    let req = Request::from_parts(parts, body);
    page::serve_csrf_exempt(app, req, move |req| join(req, false, is_post, group_id, conf_id, original)).await
}

fn sym(s: &str) -> RubyValue {
    RubyValue::Symbol(s.to_string())
}

/// Ruby truthiness.
fn truthy(v: Option<&RubyValue>) -> bool {
    !matches!(v, None | Some(RubyValue::Nil | RubyValue::Bool(false)))
}

/// The conference's `settings` hash.
struct Settings(Vec<(RubyValue, RubyValue)>);

impl Settings {
    fn decode(raw: Option<&str>) -> Result<Settings, Fallback> {
        super::conf_writes::decode_settings(raw).map(Settings)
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
        super::conf_writes::merge_bbb_settings(&mut self.0, None);
    }
    fn encode(&self) -> String {
        yaml::encode_ruby(&RubyValue::Hash(self.0.clone()))
    }
}

/// What `active?` reads of a loaded conference.
pub(super) struct ConfRef<'a> {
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
pub(super) struct Conf {
    id: i64,
    duration: Option<f64>,
    saved: ConferenceTimes,
    cur: ConferenceTimes,
    settings: Settings,
    /// Only BigBlueButton has `user_setting_fields` for `merge_user_settings`.
    bbb: bool,
}

impl Conf {
    pub(super) fn from_ref(c: &ConfRef) -> Result<Conf, Fallback> {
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
    pub(super) fn set_conference_key(&mut self, key: String) {
        self.cur.conference_key = Some(key);
    }

    pub(super) async fn save(&mut self, tx: &mut canvas_db::PgConnection, ctx_type: &str, ctx_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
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

/// `chars.sample` 8 times from `a-z0-9`.
fn random_key() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| CHARS[(*b as usize) % CHARS.len()] as char).collect()
}

async fn join(
    req: Req,
    is_course: bool,
    is_post: bool,
    raw_ctx: String,
    raw_conf: String,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    if is_post {
        let csrf_header = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
        crate::api::verify_authenticity_token(&req.ctx, &req.params, csrf_header)?;
    }
    let kind = if is_course { super::before::Kind::Course } else { super::before::Kind::Group };
    let ctx_id = match super::before::page_context(&req, kind, &raw_ctx, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx_type = if is_course { "Course" } else { "Group" };
    let ctx_path = if is_course { format!("/courses/{ctx_id}") } else { format!("/groups/{ctx_id}") };
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, if is_course { "Course" } else { "Group" }, ctx_id).await? {
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let plugins = gdb::enabled_conference_plugins(pool, &req.ctx.app.encryption_keys).await?;
    let extra = &[
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let (can_read, cc, can_add, can_edit, can_del, root_account_id, course_meta, public_name, wrap_page): (
        bool,
        bool,
        bool,
        bool,
        bool,
        i64,
        Option<(String, String)>,
        Option<String>,
        Box<dyn FnOnce(Page) -> Page + Send>,
    ) = if is_course {
        let ctx = CourseShell::load(&req, &shell, ctx_id, extra).await?;
        let r = (
            ctx.can("read"),
            ctx.can("create_conferences"),
            ctx.can("manage_course_content_add"),
            ctx.can("manage_course_content_edit"),
            ctx.can("manage_course_content_delete"),
            ctx.course.root_account_id,
            Some((
                ctx.course.name.clone().unwrap_or_default(),
                ctx.course.course_code.clone().unwrap_or_default(),
            )),
            None,
        );
        (r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, Box::new(move |p| ctx.page(p)))
    } else {
        let ctx = GroupShell::load(&req, &shell, ctx_id, extra).await?;
        let r = (
            ctx.can("read"),
            ctx.can("create_conferences"),
            ctx.can("manage_course_content_add"),
            ctx.can("manage_course_content_edit"),
            ctx.can("manage_course_content_delete"),
            ctx.group.root_account_id,
            None,
            ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default()),
        );
        (r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, Box::new(move |p| ctx.page(p)))
    };
    if shell.fake_student() {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(if is_course { "Course" } else { "Group" }, ctx_id, Some("conferences"))));
        }
        return super::pages::reject_student_view_in(&req, &shell, &headers, wrap_page, Some("conferences")).await;
    }

    let row = match super::before::find_id(&raw_conf)? {
        Some(id) => gdb::find_context_conference(pool, ctx_type, ctx_id, id).await?,
        None => None,
    };
    let Some(row) = row else {
        return super::before::context_not_found(&req, &shell, &headers, wrap_page, Some("conferences")).await;
    };
    super::before::web_conference_class(row.kind.as_deref())?;
    let me = shell.user.id;
    let my_type = jdb::participant_type(pool, row.id, me).await?;
    let can_join = (my_type.is_some() && can_read) || (cc && (can_add || can_edit || can_del));
    if !can_join {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(if is_course { "Course" } else { "Group" }, ctx_id, Some("conferences"))));
        }
        // nothing called `js_env` before `authorized_action`
        let wrap_page = Box::new(move |p| Page { js_env_from_view: true, ..wrap_page(p) });
        return super::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            wrap_page,
            public_name.as_deref(),
            Some("conferences"),
            false,
        )
        .await;
    }
    // `valid_config?`: the conference's class has a `WebConference.config`
    let plugin = |name: &str| plugins.iter().any(|p| p.name == name);
    let provider = match row.kind.as_deref() {
        Some("BigBlueButtonConference") if plugin("big_blue_button") => Some(Provider::Bbb(Bbb::load(&req.ctx).await?)),
        Some("WimbaConference") if plugin("wimba") => Some(Provider::Wimba(Wimba::load(&req.ctx).await?)),
        Some("LtiConference") if super::before::conference_tool_configured(&req.ctx, ctx_type, ctx_id).await? => Some(Provider::Lti),
        _ => None,
    };
    let Some(provider) = provider else {
        let msg = crate::i18n::t(&shell.locale, "conferences.type_disabled_error", "This type of conference is no longer enabled for this Canvas site", &[]);
        return super::before::flash_redirect_with(
            &req.ctx.app.cookie_key,
            req.ctx.clock.now().timestamp(),
            headers,
            &format!("{}{ctx_path}/conferences", shell.base_url),
            "error",
            &msg,
            true,
        );
    };
    let status = match &provider {
        Provider::Bbb(bbb) => Status::Bbb(bbb),
        Provider::Wimba(w) => Status::Wimba(w),
        // `WebConference#conference_status` is `:active`
        Provider::Lti => Status::Known(true),
    };
    let author = row.user_id == Some(me);
    let can_initiate = cc && (author || can_add);
    // `join_url` sends `avatarURL` when the plugin says `send_avatar`
    let avatar = if let Provider::Bbb(bbb) = &provider
        && truthy(Some(&bbb.config_value("send_avatar")))
    {
        Some(plain_avatar_url(&req, &shell).await?)
    } else {
        None
    };
    let new_participant = my_type.is_none();
    let join_invitation = if new_participant && gdb::notification_exists(pool, "Web Conference Invitation").await? {
        let avail = if is_course {
            canvas_db::notify_store::course_available(pool, ctx_id).await?
        } else {
            match gdb::find_active_group(pool, ctx_id).await? {
                Some(grp) if grp.context_type == "Course" => {
                    gdb::course_available_and_not_concluded(pool, grp.context_id, req.ctx.clock.now_naive()).await?
                }
                _ => true,
            }
        };
        if avail {
            let active = if is_course {
                !gdb::course_active_member_ids(pool, ctx_id, &[me]).await?.is_empty()
            } else {
                gdb::user_has_group_membership(pool, ctx_id, me).await?
            };
            if active {
                crate::notifications::plan(pool, "Web Conference Invitation", &[me], root_account_id).await?
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let cookie_key = &req.ctx.app.cookie_key;
    let membership = if is_course {
        gdb::user_course_membership_type(pool, ctx_id, me).await?
    } else if gdb::user_has_group_membership(pool, ctx_id, me).await? {
        Some("GroupMembership".to_string())
    } else {
        None
    };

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
        bbb: matches!(provider, Provider::Bbb(_)),
    };

    // `@conference_active` memoization across `:resume`, `active?(force_check: true)`, and `retouch?`
    let mut conference_active: Option<bool> = None;
    let allowed = if can_initiate {
        true
    } else {
        // `:resume`: `users.include?(user) && context.grants_right?(user, session, :read) && long_running? && active?`
        let can_resume = if my_type.is_some() && can_read && conf.duration.is_none() {
            check_active(pool, req.ctx.app.test_mode, status, &mut conf, ctx_type, ctx_id, now, false, &mut conference_active).await?
        } else {
            false
        };
        if can_resume {
            true
        } else {
            // `active?(force_check: true)`
            check_active(pool, req.ctx.app.test_mode, status, &mut conf, ctx_type, ctx_id, now, true, &mut conference_active).await?
        }
    };
    if !allowed {
        return super::before::flash_redirect_with(
            cookie_key,
            req.ctx.clock.now().timestamp(),
            &headers,
            &format!("{}{ctx_path}", shell.base_url),
            "notice",
            "That conference is not currently active",
            true,
        );
    }

    // `add_attendee`: the row keeps `initiator`; anyone attending starts it
    let mut tx = pool.begin().await?;
    let ptype = if my_type.as_ref().is_some_and(|t| t.as_deref() == Some("initiator")) { "initiator" } else { "attendee" };
    gdb::upsert_conference_participant(&mut tx, row.id, me, ptype, root_account_id, now).await?;
    conf.cur.started_at = conf.cur.started_at.or(Some(now));
    conf.save(&mut tx, ctx_type, ctx_id, now).await?;
    // `restart if ended_at && grants_right?(user, session, :initiate)`
    if conf.cur.ended_at.is_some() && can_initiate {
        let c = &mut conf.cur;
        c.start_at = c.start_at.or(Some(now));
        c.end_at = conf.duration.zip(c.start_at).map(|(d, s)| s + Duration::nanoseconds((d * 60e9) as i64));
        c.started_at = c.started_at.or(c.start_at);
        c.ended_at = None;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
    }
    tx.commit().await?;

    if let Some((n, plan)) = join_invitation {
        let table = if is_course { "courses" } else { "groups" };
        let ctx_name = canvas_db::notify_store::names(pool, table, &[ctx_id])
            .await?
            .pop()
            .unwrap_or_default();
        let base = crate::notifications::base_url(&req.ctx);
        let rendered = if plan.deliveries.is_empty() {
            Vec::new()
        } else {
            let r = crate::notifications::web_conference_invitation(&base, ctx_id, &ctx_name, &row.title);
            vec![r; plan.deliveries.len()]
        };
        canvas_db::notify_store::write(
            pool,
            &n,
            &plan,
            "WebConference",
            row.id,
            Some(root_account_id),
            &rendered,
            now,
        )
        .await?;
    }

    // `craft_url`: `(initiate_conference and touch) or return nil`, then
    // `admin_join_url` for the author or an initiator, else `participant_join_url`
    let url = match &provider {
        Provider::Bbb(bbb) => {
            // `initiate_conference`: skip BBB `create` when `conference_key && !retouch?`
            let retouch = conference_active.map_or(true, |a| !a);
            let initiated = if conf.cur.conference_key.is_some() && !retouch {
                true
            } else {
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
                    Some(v) if truthy(Some(v)) => v.clone(),
                    _ => RubyValue::Str("http://www.instructure.com".to_string()),
                };
                let ready_user = if author {
                    if cc {
                        let email = canvas_db::users::email(pool, me).await?;
                        format!("{} <{}>", shell.user.name.as_deref().unwrap_or(""), email.as_deref().unwrap_or(""))
                    } else {
                        String::new()
                    }
                } else if let Some(author_id) = row.user_id {
                    let author_can_create = author_has_create_conferences(&req, is_course, ctx_id, author_id).await?;
                    if author_can_create {
                        let author_name = jdb::user_name(pool, author_id).await?.unwrap_or_default();
                        let author_email = canvas_db::users::email(pool, author_id).await?.unwrap_or_default();
                        format!("{author_name} <{author_email}>")
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                let ready_url = format!("http://{}/api/v1{ctx_path}/conferences/{}/recording_ready", shell.default_host, row.id);
                let str = |v: String| RubyValue::Str(v);
                let flag = |key: &str| RubyValue::Bool(!truthy(s.get(key)));
                let key = conf.cur.conference_key.clone().unwrap_or_default();
                let setting = |k: &str| s.get(k).cloned().unwrap_or(RubyValue::Nil);
                let mut params: Vec<(&str, RubyValue)> = vec![
                    ("meetingID", str(key)),
                    ("name", str(row.title.clone())),
                    ("voiceBridge", str(format!("{:020}", shell.shard * 10_000_000_000_000 + row.id))),
                    ("attendeePW", setting("user_key")),
                    ("moderatorPW", setting("admin_key")),
                    ("logoutURL", return_url),
                    ("record", RubyValue::Bool(truthy(s.get("record")))),
                    ("meta_canvas-recording-ready-user", str(ready_user)),
                    ("meta_canvas-recording-ready-url", str(ready_url)),
                ];
                if let Some((cname, ccode)) = course_meta {
                    params.push(("bbbCanvasCourseName", str(cname)));
                    params.push(("bbbCanvasCourseCode", str(ccode)));
                }
                params.extend([
                    ("lockSettingsDisableCam", flag("share_webcam")),
                    ("lockSettingsDisableMic", flag("share_microphone")),
                    ("lockSettingsDisablePublicChat", flag("send_public_chat")),
                    ("lockSettingsDisablePrivateChat", flag("send_private_chat")),
                    ("guestPolicy", str((if truthy(s.get("enable_waiting_room")) { "ASK_MODERATOR" } else { "ALWAYS_ACCEPT" }).to_string())),
                    ("webcamsOnlyForModerator", flag("share_other_webcams")),
                ]);
                let use_fallback = bbb.uses_fallback(Some(&s.encode()));
                match bbb.request_values(pool, req.ctx.app.test_mode, "create", &params, use_fallback).await? {
                    Some(res) => {
                        // `settings[:create_time] = response[:createTime]; save`
                        let create_time = res.get("createTime").map_or(RubyValue::Nil, bbb::xml_value_to_ruby);
                        conf.settings.set("create_time", create_time);
                        let mut tx = pool.begin().await?;
                        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
                        tx.commit().await?;
                        true
                    }
                    None => false,
                }
            };

            if initiated {
            jdb::touch_conference(pool, row.id, now).await?;
            let s = &conf.settings;
            let user_id = me.to_string();
            let pw_key = if author || can_initiate { "admin_key" } else { "user_key" };
            let setting = |k: &str| s.get(k).cloned().unwrap_or(RubyValue::Nil);
            let key = conf.cur.conference_key.clone().unwrap_or_default();
            let mut join = vec![
                ("fullName", RubyValue::Str(shell.user.short_name().to_string())),
                ("meetingID", RubyValue::Str(key)),
                ("password", setting(pw_key)),
                ("userID", RubyValue::Str(user_id)),
                ("createTime", setting("create_time")),
            ];
            if let Some(url) = avatar {
                join.push(("avatarURL", RubyValue::Str(url)));
            }
            if let Some(pronouns) = shell.user.pronouns.as_deref() {
                join.push(("userdataPronouns", RubyValue::Str(pronouns.to_string())));
            }
            bbb.generate_request_values("join", &join, false)
            } else {
                None
            }
        }
        Provider::Wimba(w) => {
            let user = WimbaUser::load(pool, &shell.user).await.map_err(Fallback::after_write)?;
            wimba_craft_url(&req, w, &mut conf, &row.title, &user, author || can_initiate, ctx_type, ctx_id)
                .await
                .map_err(Fallback::after_write)?
        }
        Provider::Lti => {
            // `LtiConference#admin_join_url` / `#participant_join_url` take no
            // arguments: the ArgumentError goes to the action's `rescue`
            jdb::touch_conference(pool, row.id, now).await.map_err(Fallback::after_write)?;
            crate::api::error_report::capture(&req.ctx, &parts, "ArgumentError", "wrong number of arguments (given 2, expected 0)", vec![], None)
                .await
                .map_err(Fallback::after_write)?;
            let msg = crate::i18n::t_inferred(&shell.locale, "There was an error joining the conference.", &[]);
            let res = super::before::flash_redirect_with(
                cookie_key,
                req.ctx.clock.now().timestamp(),
                headers,
                &format!("{}{ctx_path}/conferences", shell.base_url),
                "error",
                &msg,
                true,
            )
            .map_err(Fallback::after_write)?;
            log_participate(&req, &row, me, ctx_type, ctx_id, root_account_id, membership.as_deref(), now).await?;
            return Ok(res);
        }
    };
    let res = match url {
        Some(url) => crate::routes::modules::redirect_302(&url, true).map_err(Fallback::after_write)?,
        None => super::before::flash_redirect_with(
            cookie_key,
            req.ctx.clock.now().timestamp(),
            headers,
            &format!("{}{ctx_path}", shell.base_url),
            "error",
            "There was an error joining the conference",
            true,
        )
        .map_err(Fallback::after_write)?,
    };

    log_participate(&req, &row, me, ctx_type, ctx_id, root_account_id, membership.as_deref(), now).await?;
    Ok(res)
}

/// `log_asset_access(@conference, "conferences", "conferences", "participate")`.
#[allow(clippy::too_many_arguments)]
async fn log_participate(
    req: &Req,
    row: &gdb::ConferenceRow,
    me: i64,
    ctx_type: &str,
    ctx_id: i64,
    root_account_id: i64,
    membership: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    canvas_db::discussions_store::log_asset_participate(
        req.ctx.app.db.default_pool(),
        me,
        ctx_type,
        ctx_id,
        root_account_id,
        &format!("web_conference_{}", row.id),
        "conferences",
        "conferences",
        Some(&row.title),
        membership,
        now,
    )
    .await?;
    Ok(())
}

/// The conference class whose config `valid_config?` found.
enum Provider {
    Bbb(Bbb),
    /// One object, so the status checks and `craft_url` share `@auth_cookie`.
    Wimba(Wimba),
    Lti,
}

/// `WimbaConference#craft_url`: `initiate_conference` (`createClass` and
/// a saved `conference_key` the first time), `touch`, then the role and
/// the launcher URL. `None` where Rails gets `nil`.
#[allow(clippy::too_many_arguments)]
async fn wimba_craft_url(
    req: &Req,
    w: &Wimba,
    conf: &mut Conf,
    title: &str,
    user: &WimbaUser,
    admin: bool,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<Option<String>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let test_mode = req.ctx.app.test_mode;
    let now = req.ctx.clock.now_naive();
    let uuid = super::wimba::conference_uuid(pool, conf.id).await?;
    let room = wimba_id(&uuid);
    if conf.cur.conference_key.is_none() {
        let longname: String = title.chars().take(50).collect();
        let opts = [("target", room.as_str()), ("longname", &longname), ("preview", "0"), ("auto_open_new_archives", "1")];
        if w.send_request(pool, test_mode, "createClass", &opts).await?.is_none() {
            return Ok(None);
        }
        conf.set_conference_key(uuid);
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    }
    jdb::touch_conference(pool, conf.id, now).await?;
    let role = if admin { "Instructor" } else { "Student" };
    if !w.add_user_to_conference(pool, test_mode, &room, user, role).await? {
        return Ok(None);
    }
    w.join_url(pool, test_mode, user, &room).await
}

/// Where `conference_status` comes from.
#[derive(Clone, Copy)]
pub(super) enum Status<'a> {
    /// BigBlueButton's `isMeetingRunning`, and `end` on `close`.
    Bbb(&'a Bbb),
    /// Wimba's `statusClass`, asked only when `active?` gets that far.
    Wimba(&'a Wimba),
    /// A status the caller already has (WebConference's default `:active`).
    Known(bool),
}

/// `WebConference#active?(force_check:, allow_check: true)`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn check_active(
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
        if conf.cur.start_at.is_some_and(|s| conf.cur.end_at.is_none_or(|e| now > s && now < e)) {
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
        let start = conf.cur.start_at.unwrap_or(now);
        conf.cur.start_at = Some(start);
        let base = start.min(now);
        conf.cur.end_at = Some(base + Duration::nanoseconds((conf.duration.unwrap() * 60e9) as i64));
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    } else if running && conf.cur.end_at.is_some_and(|e| e < now - Duration::minutes(15)) && conf.cur.ended_at.is_none() {
        conf.cur.ended_at = Some(now);
        conf.cur.start_at = conf.cur.start_at.or(conf.cur.started_at);
        conf.cur.end_at = conf.cur.end_at.or(conf.cur.ended_at);
        *conference_active = Some(false);
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    } else if !running && conf.cur.started_at.is_some() && conf.cur.end_at.is_some_and(|e| e < now) && conf.cur.ended_at.is_none() {
        // `BigBlueButtonConference#close`: `end_meeting` then `super`
        if let Status::Bbb(bbb) = status {
            let admin_pw = conf.settings.get("admin_key").cloned().unwrap_or(RubyValue::Nil);
            let use_fb = bbb.uses_fallback(conf.cur.settings.as_deref());
            let end = [("meetingID", RubyValue::Str(key.to_string())), ("password", admin_pw)];
            let _ = bbb.request_values(pool, test_mode, "end", &end, use_fb).await?;
        }
        conf.cur.ended_at = Some(now);
        conf.cur.start_at = conf.cur.start_at.or(conf.cur.started_at);
        conf.cur.end_at = conf.cur.end_at.or(conf.cur.ended_at);
        let mut tx = pool.begin().await?;
        conf.save(&mut tx, ctx_type, ctx_id, now).await?;
        tx.commit().await?;
    }
    Ok(conference_active.unwrap_or(false))
}

/// `User#avatar_url` with no arguments or request: the stored image when
/// there is one, else a gravatar or the default avatar on the default host.
async fn plain_avatar_url(req: &Req, shell: &Shell) -> Result<String, Fallback> {
    use canvas_serializers::avatar;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    // `avatar_fallback_url(nil, nil)`: `HostUrl.protocol`, the CDN or default host
    let origin = format!("http://{}", req.cdn_host.as_deref().unwrap_or(&shell.default_host));
    let fallback = avatar::avatar_fallback_url(None, &origin);
    let source = canvas_db::users::avatar_info(pool, me).await?.and_then(|i| i.avatar_image_source);
    let stored = match shell.user.avatar_image_url.as_deref() {
        Some(img) if matches!(source.as_deref(), Some("attachment" | "external"))
            && crate::routes::users::profile_api::file_association_access_any_ctx(&req.ctx, me).await? =>
        {
            Some(avatar::avatar_location(me, img).unwrap_or_else(|| img.to_string()))
        }
        other => other.map(str::to_string),
    };
    Ok(match (stored, source.as_deref()) {
        (Some(url), _) => url,
        (None, Some("gravatar")) => {
            let email = canvas_db::users::email(pool, me).await?;
            avatar::gravatar_url(email.as_deref(), 50, None, &origin)
        }
        _ => fallback,
    })
}

async fn author_has_create_conferences(
    req: &Req,
    is_course: bool,
    ctx_id: i64,
    author_id: i64,
) -> Result<bool, Fallback> {
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    use canvas_policy::Policy;
    let pool = req.ctx.app.db.default_pool();
    let scope = if is_course {
        GroupScope {
            users: vec![UserId(author_id)],
            courses: vec![CourseId(ctx_id)],
            ..Default::default()
        }
    } else {
        GroupScope {
            users: vec![UserId(author_id)],
            groups: vec![ctx_id],
            ..Default::default()
        }
    };
    let facts = load_groups(pool, &scope).await?;
    let now = req.ctx.clock.now_naive();
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let res = if is_course {
        let Some(pc) = facts.courses.get(&CourseId(ctx_id)) else {
            return Ok(false);
        };
        flags
            .settle(&env, |f| Policy::new(&facts, f, now).grants(pc, Some(UserId(author_id)), "create_conferences"))
            .await?
    } else {
        let Some(pg) = facts.group_facts.groups.get(&ctx_id) else {
            return Ok(false);
        };
        flags
            .settle(&env, |f| Policy::new(&facts, f, now).grants(pg, Some(UserId(author_id)), "create_conferences"))
            .await?
    };
    Ok(res)
}

