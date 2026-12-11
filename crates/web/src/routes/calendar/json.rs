//! JSON serializers for `calendar`:
//! - `Api::V1::CalendarEvent#calendar_event_json`
//! - `Api::V1::CalendarEvent#appointment_group_json`
//! - `Api::V1::AccountCalendar#account_calendar_json`
//! - `RruleHelper#rrule_to_natural_language`

use std::collections::HashMap;

use canvas_db::calendar_rows::{
    AccountCalRow, AppointmentGroupContextRow, AppointmentGroupRow, AppointmentGroupSubContextRow,
    CalendarEventRow, CourseCalRow, GroupCalRow, SectionCalRow, UserCalRow,
};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::group::{GroupJsonOpts, GroupRows, group_json};
use canvas_serializers::{Rows, View};
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{
    AgRights, ContextRef, ag_participant_type, calendar_event_grants, course_color,
    course_friendly_name, html_needs_ruby_rewrite,
};
use crate::api::Fallback;

/// Preloaded data needed to serialize calendar events and appointment groups.
#[derive(Default)]
pub(crate) struct EventRenderData {
    pub courses: HashMap<i64, CourseCalRow>,
    pub sections: HashMap<i64, SectionCalRow>,
    pub groups: HashMap<i64, GroupCalRow>,
    pub accounts: HashMap<i64, AccountCalRow>,
    pub users: HashMap<i64, UserCalRow>,
    pub ags: HashMap<i64, AppointmentGroupRow>,
    pub ag_contexts: HashMap<i64, Vec<AppointmentGroupContextRow>>,
    pub ag_sub_contexts: HashMap<i64, Vec<AppointmentGroupSubContextRow>>,
    pub child_events: HashMap<i64, Vec<CalendarEventRow>>,
    pub parent_events: HashMap<i64, CalendarEventRow>,
    pub ag_appointments: HashMap<i64, Vec<CalendarEventRow>>,
    pub ag_rights: HashMap<i64, AgRights>,
    pub ag_common_codes: HashMap<i64, Vec<String>>,
    /// Per appointment group: the user's eligible participant (`User(uid)` or `Group(gid)`).
    pub ag_participant: HashMap<i64, ContextRef>,
    /// Per appointment group: all reservation child events across all slots.
    pub ag_all_reservations: HashMap<i64, Vec<CalendarEventRow>>,
    /// Course nicknames for the viewer (`course_id -> nickname`).
    pub course_nicknames: HashMap<i64, String>,
    /// Whether `Account.site_admin.feature_enabled?(:observer_appointment_groups)`.
    pub observer_ag_flag: bool,
    /// Shared serializer rows (loaded when `include` needs `user_json` / `participants`).
    pub ser_rows: Option<Rows>,
    /// Shared group serializer rows (loaded when `include` needs `group_json` / `participants`).
    pub group_rows: Option<GroupRows>,
    /// Per `(ag_id, user_id)`: context codes in common with that event user for `common_ag_context_codes`.
    pub ag_event_user_codes: HashMap<(i64, i64), Vec<String>>,
    /// Current request timestamp for `group_json`.
    pub now: NaiveDateTime,
    /// Pre-rewritten `api_user_content` descriptions keyed by `calendar_event.id`.
    pub rewritten_descriptions: HashMap<i64, Result<String, &'static str>>,
    /// `api_conference_json` per web conference id, when `include` asked for
    /// `web_conference` (`None`: not loaded).
    pub conferences: Option<HashMap<i64, Value>>,
    /// First `Course` ID in Postgres heap order for multi-context `effective_context_code`
    /// strings, matching `ActiveRecord::Base.find_all_by_asset_string(ecc).first`.
    pub effective_course_first: HashMap<String, i64>,
}

impl EventRenderData {
    pub fn context_name(&self, ctx: ContextRef) -> Option<String> {
        match ctx {
            ContextRef::Course(id) => self.courses.get(&id).and_then(|c| {
                course_friendly_name(c)
                    .or_else(|| self.course_nicknames.get(&id).cloned())
                    .or_else(|| c.name.clone())
            }),
            ContextRef::User(id) => self.users.get(&id).and_then(|u| u.name.clone()),
            ContextRef::Group(id) => self.groups.get(&id).and_then(|g| g.name.clone()),
            ContextRef::Account(id) => self.accounts.get(&id).and_then(|a| a.name.clone()),
            ContextRef::CourseSection(id) => self
                .sections
                .get(&id)
                .and_then(|s| self.context_name(ContextRef::Course(s.course_id))),
            ContextRef::AppointmentGroup(_) => None,
        }
    }

    pub fn context_color(&self, ctx: ContextRef) -> Value {
        match ctx {
            ContextRef::Course(id) => self
                .courses
                .get(&id)
                .and_then(course_color)
                .map_or(Value::Null, Value::String),
            _ => Value::Null,
        }
    }

    pub fn effective_context(&self, event: &CalendarEventRow) -> Option<ContextRef> {
        if let Some(ecc) = event.effective_context_code.as_deref() {
            if let Some(&cid) = self.effective_course_first.get(ecc) {
                return Some(ContextRef::Course(cid));
            }
            let first = ecc.split(',').next().unwrap_or("");
            if let Ok(Some(ctx)) = ContextRef::parse(first) {
                return Some(ctx);
            }
        }
        ContextRef::from_type_id(&event.context_type, event.context_id)
    }
}

pub(crate) fn fmt_time(t: Option<NaiveDateTime>) -> Value {
    match t {
        Some(dt) => Value::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        None => Value::Null,
    }
}

pub(crate) fn fmt_date(d: Option<NaiveDate>) -> Value {
    match d {
        Some(date) => Value::String(date.format("%Y-%m-%d").to_string()),
        None => Value::Null,
    }
}

pub(crate) fn opt_str(s: &Option<String>) -> Value {
    match s {
        Some(v) => Value::String(v.clone()),
        None => Value::Null,
    }
}

/// Options for `calendar_event_json`.
#[derive(Default)]
pub(crate) struct EventJsonOpts<'a> {
    pub includes: &'a [String],
    pub excludes: &'a [String],
    pub appointment_group_id: Option<i64>,
    pub current_participant: Option<ContextRef>,
    pub url_override: Option<bool>,
    pub child_events_count: Option<usize>,
    pub effective_context: Option<ContextRef>,
    /// Controller `@context` for `user_json` when rendering appointment participants.
    pub user_json_context: Option<ContextRef>,
    pub for_scheduler: bool,
    pub duplicates: Option<&'a [CalendarEventRow]>,
}

/// `Api::V1::CalendarEvent#calendar_event_json`.
pub(crate) fn calendar_event_json(
    event: &CalendarEventRow,
    data: &EventRenderData,
    p: &Policy,
    viewer: Option<i64>,
    domain_root: i64,
    origin: &str,
    opts: &EventJsonOpts<'_>,
) -> Result<Value, Fallback> {
    let viewer_uid = viewer.map(UserId);
    let ctx = ContextRef::from_type_id(&event.context_type, event.context_id)
        .ok_or(Fallback("unknown event context_type"))?;

    let exclude_desc = opts.excludes.iter().any(|e| e == "description");
    let desc_val: Option<String> = if exclude_desc {
        None
    } else if let Some(res) = data.rewritten_descriptions.get(&event.id) {
        match res {
            Ok(s) => Some(s.clone()),
            Err(reason) => return Err(Fallback(reason)),
        }
    } else if let Some(desc) = event.description.as_deref() {
        if !desc.is_empty() && html_needs_ruby_rewrite(desc) {
            return Err(Fallback("api_user_content HTML rewrite"));
        }
        Some(desc.to_string())
    } else {
        None
    };

    let parent_event = event
        .parent_calendar_event_id
        .and_then(|pid| data.parent_events.get(&pid));

    // Resolve appointment group
    let ag_id = opts.appointment_group_id.or_else(|| {
        if let Some(pe) = parent_event {
            if pe.context_type == "AppointmentGroup" {
                return Some(pe.context_id);
            }
        }
        if event.context_type == "AppointmentGroup" {
            Some(event.context_id)
        } else {
            None
        }
    });
    let ag = ag_id.and_then(|id| data.ags.get(&id));
    let ag_r = ag_id.and_then(|id| data.ag_rights.get(&id));

    let children: &[CalendarEventRow] = data
        .child_events
        .get(&event.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    // Base `api_json` attributes in exact Rails `only:` order!
    let mut h = Map::new();
    h.insert("id".into(), json!(event.id));
    h.insert("created_at".into(), fmt_time(Some(event.created_at)));
    h.insert("updated_at".into(), fmt_time(Some(event.updated_at)));
    h.insert("start_at".into(), fmt_time(event.start_at));
    h.insert("end_at".into(), fmt_time(event.end_at));
    h.insert("all_day".into(), Value::Bool(event.all_day.unwrap_or(false)));
    h.insert("all_day_date".into(), fmt_date(event.all_day_date));
    let mut title = event.title.clone().unwrap_or_default();
    if event.context_type == "CourseSection" {
        if let Some(sec) = data.sections.get(&event.context_id) {
            let suffix = format!(" ({})", sec.name);
            if !title.ends_with(&suffix) {
                title.push_str(&suffix);
            }
        }
    }
    h.insert("title".into(), Value::String(title));
    h.insert("workflow_state".into(), Value::String(event.workflow_state.clone()));
    h.insert("comments".into(), opt_str(&event.comments));
    h.insert("series_uuid".into(), opt_str(&event.series_uuid));
    h.insert("rrule".into(), opt_str(&event.rrule));
    h.insert("blackout_date".into(), Value::Bool(event.blackout_date));

    if viewer.is_some() {
        h.insert("location_address".into(), opt_str(&event.location_address));
        h.insert("location_name".into(), opt_str(&event.location_name));
    }

    h.insert("type".into(), Value::String("event".into()));
    if !exclude_desc {
        h.insert("description".into(), opt_str(&desc_val));
    }

    let mut include_child_events = opts.includes.iter().any(|i| i == "child_events");
    let child_count = if include_child_events {
        children.len()
    } else {
        opts.child_events_count.unwrap_or(children.len())
    };
    h.insert("child_events_count".into(), json!(child_count));

    let own_context_code = event
        .context_code
        .clone()
        .unwrap_or_else(|| ctx.asset_string());
    let mut context_code_set = false;

    if let Some(ecc) = event.effective_context_code.as_deref() {
        if let (Some(ag_row), true) = (ag, include_child_events) {
            let common = data
                .ag_common_codes
                .get(&ag_row.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            // `common_ag_context_codes(appointment_group, user, event, for_scheduler)`
            let ecc_parts: Vec<&str> = ecc.split(',').collect();
            let effective_common: Vec<String> = if !opts.for_scheduler {
                let event_uid = event.user_id.or_else(|| {
                    let unique: std::collections::HashSet<Option<i64>> = children
                        .iter()
                        .map(|c| (c.context_type == "User").then_some(c.context_id).or(c.user_id))
                        .collect();
                    if unique.len() == 1 {
                        unique.into_iter().next().flatten()
                    } else {
                        None
                    }
                });
                if let Some(euid) = event_uid {
                    if let Some(ev_codes) = data.ag_event_user_codes.get(&(ag_row.id, euid)) {
                        common
                            .iter()
                            .filter(|c| ev_codes.contains(c))
                            .cloned()
                            .collect()
                    } else {
                        common.to_vec()
                    }
                } else {
                    common.to_vec()
                }
            } else {
                common.to_vec()
            };
            let matched = ecc_parts
                .iter()
                .find(|c| effective_common.iter().any(|cc| cc == *c));
            if let Some(&m) = matched {
                // Ruby: `hash["context_code"] = hash["effective_context_code"] = matched_common_context`
                h.insert("effective_context_code".into(), Value::String(m.to_string()));
                h.insert("context_code".into(), Value::String(m.to_string()));
                context_code_set = true;
            } else {
                include_child_events = false;
                h.insert("child_events".into(), Value::Array(vec![]));
                h.insert("child_events_count".into(), json!(0));
                h.insert("effective_context_code".into(), Value::String(ecc.to_string()));
            }
        } else {
            h.insert("effective_context_code".into(), Value::String(ecc.to_string()));
        }
        h.insert("all_context_codes".into(), Value::String(ecc.to_string()));
    } else {
        h.insert("all_context_codes".into(), Value::String(own_context_code.clone()));
    }
    if !context_code_set {
        h.insert("context_code".into(), Value::String(own_context_code));
    }
    h.insert(
        "context_name".into(),
        data.context_name(ctx)
            .map_or(Value::Null, Value::String),
    );
    h.insert("context_color".into(), data.context_color(ctx));
    h.insert(
        "parent_event_id".into(),
        event.parent_calendar_event_id.map_or(Value::Null, |id| json!(id)),
    );
    let hidden = if viewer.is_some() {
        ag.is_none() && !children.is_empty()
    } else {
        false
    };
    h.insert("hidden".into(), Value::Bool(hidden));

    if opts.includes.iter().any(|i| i == "participants") {
        match event.context_type.as_str() {
            "User" => {
                let ser_rows = data
                    .ser_rows
                    .as_ref()
                    .ok_or(Fallback("participants user_json rows"))?;
                let v = View {
                    p,
                    rows: ser_rows,
                    viewer,
                    domain_root,
                    origin,
                };
                let uj = match opts.user_json_context {
                    Some(ContextRef::Course(cid)) if ser_rows.courses.contains_key(&cid) => v
                        .user_json(&canvas_serializers::user::UserArgs {
                            user: event.context_id,
                            includes: &[],
                            course: Some(cid),
                            enrollments: None,
                            excludes: &[],
                        })
                        .map_err(Fallback::from)?,
                    Some(ContextRef::User(ctx_uid)) => {
                        let base = v
                            .user_json(&canvas_serializers::user::UserArgs {
                                user: event.context_id,
                                includes: &[],
                                course: None,
                                enrollments: None,
                                excludes: &[],
                            })
                            .map_err(Fallback::from)?;
                        augment_user_json_for_user_context(
                            base,
                            event.context_id,
                            ctx_uid,
                            viewer,
                            domain_root,
                            ser_rows,
                            p,
                        )
                    }
                    _ => v
                        .user_json(&canvas_serializers::user::UserArgs {
                            user: event.context_id,
                            includes: &[],
                            course: None,
                            enrollments: None,
                            excludes: &[],
                        })
                        .map_err(Fallback::from)?,
                };
                h.insert("user".into(), Value::Object(uj));
            }
            "Group" => {
                let ser_rows = data
                    .ser_rows
                    .as_ref()
                    .ok_or(Fallback("participants group_json rows"))?;
                let gr = data
                    .group_rows
                    .as_ref()
                    .ok_or(Fallback("participants group_json rows"))?;
                let v = View {
                    p,
                    rows: ser_rows,
                    viewer,
                    domain_root,
                    origin,
                };
                let ctx_course = match opts.user_json_context {
                    Some(ContextRef::Course(cid)) if ser_rows.courses.contains_key(&cid) => Some(cid),
                    _ => None,
                };
                let inc_users = vec!["users".to_string()];
                let gj = group_json(
                    &v,
                    gr,
                    event.context_id,
                    &GroupJsonOpts {
                        includes: &inc_users,
                        include_inactive_users: false,
                        now: data.now,
                        context_course: ctx_course,
                    },
                )
                .map_err(Fallback::from)?;
                h.insert("group".into(), Value::Object(gj));
            }
            _ => {}
        }
    }

    let mut own_reservation = false;
    if let Some(ag_row) = ag {
        let sub_ctxs = data
            .ag_sub_contexts
            .get(&ag_row.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        h.insert("appointment_group_id".into(), json!(ag_row.id));
        h.insert(
            "appointment_group_url".into(),
            Value::String(format!("{origin}/api/v1/appointment_groups/{}", ag_row.id)),
        );
        h.insert(
            "can_manage_appointment_group".into(),
            Value::Bool(ag_r.is_some_and(|r| r.manage)),
        );
        h.insert(
            "participant_type".into(),
            Value::String(ag_participant_type(sub_ctxs).into()),
        );
        if let Some(cp) = opts.current_participant {
            if cp.context_type() == event.context_type && cp.id() == event.context_id {
                own_reservation = true;
                h.insert("own_reservation".into(), Value::Bool(true));
            }
        }
    }

    let mut reserved = false;
    let mut participant_ctx: Option<ContextRef> = None;
    if event.context_type == "AppointmentGroup" {
        if let Some(ag_row) = ag {
            if ag_r.is_some_and(|r| r.reserve) {
                let part = data.ag_participant.get(&ag_row.id).copied();
                participant_ctx = part;
                let part_children: Vec<&CalendarEventRow> = match part {
                    Some(pc) => children
                        .iter()
                        .filter(|c| c.context_type == pc.context_type() && c.context_id == pc.id())
                        .collect(),
                    None => vec![],
                };
                reserved = !part_children.is_empty();
                let comments = part_children
                    .iter()
                    .filter_map(|c| c.comments.as_deref())
                    .collect::<Vec<_>>()
                    .join(", ");
                h.insert("reserved".into(), Value::Bool(reserved));
                h.insert("reserve_comments".into(), Value::String(comments));
                let pid_str = match part {
                    Some(pc) => pc.id().to_string(),
                    None => "%7B%7B%20id%20%7D%7D".to_string(),
                };
                h.insert(
                    "reserve_url".into(),
                    Value::String(format!(
                        "{origin}/api/v1/calendar_events/{}/reservations/{pid_str}",
                        event.id
                    )),
                );
            } else {
                h.insert(
                    "reserve_url".into(),
                    Value::String(format!(
                        "{origin}/api/v1/calendar_events/{}/reservations/%7B%7B%20id%20%7D%7D",
                        event.id
                    )),
                );
            }
            let limit = if event.override_participants_per_appointment.unwrap_or(false) {
                event.participants_per_appointment
            } else {
                ag_row.participants_per_appointment
            };
            if let Some(limit) = limit {
                let avail = (limit as isize - children.len() as isize).max(0);
                h.insert("available_slots".into(), json!(avail));
                h.insert("participants_per_appointment".into(), json!(limit));
            }
        }
    }

    if include_child_events || reserved {
        h.insert("child_events".into(), Value::Array(vec![]));
    }
    let effective_count = h["child_events_count"].as_u64().unwrap_or(0);
    if include_child_events && effective_count > 0 {
        let can_read_children = calendar_event_grants(
            p,
            event,
            parent_event,
            !children.is_empty(),
            viewer_uid,
            "read_child_events",
            ag_r,
        );
        if can_read_children || reserved {
            let visible_children: Vec<&CalendarEventRow> = if can_read_children {
                children.iter().collect()
            } else if let Some(pc) = participant_ctx {
                children
                    .iter()
                    .filter(|c| c.context_type == pc.context_type() && c.context_id == pc.id())
                    .collect()
            } else {
                vec![]
            };
            let can_manage = calendar_event_grants(
                p,
                event,
                parent_event,
                !children.is_empty(),
                viewer_uid,
                "manage",
                ag_r,
            );
            let child_inc: Vec<String> = if ag.is_some() {
                vec!["participants".into()]
            } else {
                vec![]
            };
            let mut rendered = Vec::with_capacity(visible_children.len());
            for child in visible_children {
                rendered.push(calendar_event_json(
                    child,
                    data,
                    p,
                    viewer,
                    domain_root,
                    origin,
                    &EventJsonOpts {
                        includes: &child_inc,
                        excludes: &[],
                        appointment_group_id: ag_id,
                        current_participant: participant_ctx,
                        url_override: Some(can_manage),
                        child_events_count: Some(0),
                        effective_context: opts.effective_context,
                        user_json_context: opts.user_json_context,
                        for_scheduler: opts.for_scheduler,
                        duplicates: None,
                    },
                )?);
            }
            h.insert("child_events".into(), Value::Array(rendered));
        }
    }

    if let Some(wid) = event.web_conference_id.filter(|_| opts.includes.iter().any(|i| i == "web_conference")) {
        let confs = data.conferences.as_ref().ok_or(Fallback("web_conference serializer"))?;
        // a disabled plugin's conference isn't rendered
        if let Some(conf) = confs.get(&wid) {
            let cid = conf["context_id"].as_i64().ok_or(Fallback("web_conference serializer"))?;
            let participant = viewer.is_some_and(|v| conf["users"].as_array().is_some_and(|a| a.contains(&json!(v))));
            let allowed = match conf["context_type"].as_str() {
                Some("Course") => {
                    let c = p.facts.courses.get(&CourseId(cid)).ok_or(Fallback("web_conference serializer context facts"))?;
                    let manages = viewer.is_some()
                        && p.grants(c, viewer_uid, "create_conferences")
                        && ["manage_course_content_add", "manage_course_content_delete", "manage_course_content_edit"]
                            .iter()
                            .any(|r| p.grants(c, viewer_uid, r));
                    (participant && p.grants(c, viewer_uid, "read")) || manages
                }
                Some("Group") => {
                    let g = p.facts.group_facts.groups.get(&cid).ok_or(Fallback("web_conference serializer context facts"))?;
                    let manages = viewer.is_some()
                        && p.grants(g, viewer_uid, "create_conferences")
                        && ["manage_course_content_add", "manage_course_content_delete", "manage_course_content_edit"]
                            .iter()
                            .any(|r| p.grants(g, viewer_uid, r));
                    (participant && p.grants(g, viewer_uid, "read")) || manages
                }
                _ => false,
            };
            if allowed {
                h.insert("web_conference".into(), conf.clone());
            }
        }
    }

    let include_url = match opts.url_override {
        Some(ov) => ov || own_reservation,
        None => calendar_event_grants(
            p,
            event,
            parent_event,
            !children.is_empty(),
            viewer_uid,
            "read",
            ag_r,
        ),
    };
    if include_url {
        h.insert(
            "url".into(),
            Value::String(format!("{origin}/api/v1/calendar_events/{}", event.id)),
        );
    }

    let html_ctx = opts
        .effective_context
        .or_else(|| data.effective_context(event));
    h.insert(
        "html_url".into(),
        Value::String(calendar_url_for(origin, html_ctx, Some(event.id))),
    );

    let mut dup_arr = Vec::new();
    if let Some(dups) = opts.duplicates {
        for dupe in dups {
            let dj = calendar_event_json(
                dupe,
                data,
                p,
                viewer,
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: opts.includes,
                    excludes: opts.excludes,
                    appointment_group_id: opts.appointment_group_id,
                    current_participant: opts.current_participant,
                    url_override: opts.url_override,
                    child_events_count: opts.child_events_count,
                    effective_context: opts.effective_context,
                    user_json_context: opts.user_json_context,
                    for_scheduler: opts.for_scheduler,
                    duplicates: None,
                },
            )?;
            let mut wrap = Map::new();
            wrap.insert("calendar_event".into(), dj);
            dup_arr.push(Value::Object(wrap));
        }
    }
    h.insert("duplicates".into(), Value::Array(dup_arr));

    h.insert("important_dates".into(), Value::Bool(event.important_dates));
    h.insert("blackout_date".into(), Value::Bool(event.blackout_date));

    if let (Some(_uuid), Some(rrule)) = (event.series_uuid.as_deref(), event.rrule.as_deref()) {
        h.insert("series_head".into(), Value::Bool(event.series_head.unwrap_or(false)));
        if opts.includes.iter().any(|i| i == "series_natural_language") {
            let nl = rrule_to_natural_language(rrule)
                .map_or(Value::Null, Value::String);
            h.insert("series_natural_language".into(), nl);
        }
    }

    Ok(Value::Object(h))
}

/// Matches `Api::V1::User#user_json` pseudonym/SIS fields when `@context` is a `User`
/// (`CalendarEventsApiController#get_options` sets `@context ||= user`).
fn augment_user_json_for_user_context(
    base: Map<String, Value>,
    target_user_id: i64,
    ctx_user_id: i64,
    viewer: Option<i64>,
    domain_root: i64,
    ser_rows: &Rows,
    p: &Policy,
) -> Map<String, Value> {
    let Some(vid) = viewer else {
        return base;
    };
    let me = Some(UserId(vid));
    let ctx_user = p.facts.users.get(&UserId(ctx_user_id));
    let ctx_grants = |right: &str| ctx_user.is_some_and(|u| p.grants(u, me, right));
    let domain_acct = p.account(AccountId(domain_root));
    let can_manage_sis = p.grants(domain_acct, me, "manage_sis");
    let can_read_sis = p.grants(domain_acct, me, "read_sis") || can_manage_sis;
    let can_view_logins = vid == ctx_user_id || ctx_grants("view_user_logins");
    let is_admin = can_view_logins
        || ctx_grants("manage_students")
        || ctx_grants("read_sis")
        || can_manage_sis
        || p.facts.account_users.iter().any(|m| {
            m.user == UserId(vid) && m.account == AccountId(domain_root)
        });
    if !is_admin {
        return base;
    }

    let pseudonym = ser_rows.pseudonyms.get(&target_user_id).and_then(|list| {
        list.iter()
            .find(|ps| ps.account_id == domain_root)
            .or_else(|| list.first())
    });

    let mut extra: Vec<(String, Value)> = Vec::new();
    if can_read_sis {
        extra.push((
            "sis_user_id".into(),
            pseudonym
                .and_then(|ps| ps.sis_user_id.clone())
                .map_or(Value::Null, Value::String),
        ));
        extra.push((
            "integration_id".into(),
            pseudonym
                .and_then(|ps| ps.integration_id.clone())
                .map_or(Value::Null, Value::String),
        ));
    }
    if can_manage_sis {
        extra.push((
            "sis_import_id".into(),
            pseudonym
                .and_then(|ps| ps.sis_batch_id)
                .map_or(Value::Null, |id| json!(id)),
        ));
    }
    if can_view_logins {
        if let Some(ps) = pseudonym {
            extra.push(("login_id".into(), Value::String(ps.unique_id.clone())));
        }
    }
    if extra.is_empty() {
        return base;
    }

    let mut out = Map::with_capacity(base.len() + extra.len());
    let mut inserted = false;
    for (k, v) in base {
        let after_short = k == "short_name";
        out.insert(k, v);
        if after_short {
            for (ek, ev) in extra.drain(..) {
                out.insert(ek, ev);
            }
            inserted = true;
        }
    }
    if !inserted {
        for (ek, ev) in extra {
            out.insert(ek, ev);
        }
    }
    out
}

/// `ApplicationController#calendar_url_for(context, event:)`.
pub(crate) fn calendar_url_for(
    origin: &str,
    ctx: Option<ContextRef>,
    event_id: Option<i64>,
) -> String {
    // Rails `calendar_url(options[:query])` sorts query params alphabetically:
    // `event_id` before `include_contexts`
    let mut parts = Vec::new();
    if let Some(eid) = event_id {
        parts.push(format!("event_id={eid}"));
    }
    if let Some(c) = ctx {
        parts.push(format!("include_contexts={}", c.asset_string()));
    }
    if parts.is_empty() {
        format!("{origin}/calendar")
    } else {
        format!("{origin}/calendar?{}", parts.join("&"))
    }
}

/// `Api::V1::CalendarEvent#appointment_group_json`.
pub(crate) fn appointment_group_json(
    ag: &AppointmentGroupRow,
    data: &EventRenderData,
    p: &Policy,
    viewer: i64,
    domain_root: i64,
    origin: &str,
    includes: &[String],
    include_past_appointments: bool,
    now: NaiveDateTime,
    new_appointments: Option<&[CalendarEventRow]>,
) -> Result<Value, Fallback> {
    let ag_ctxs = data.ag_contexts.get(&ag.id).map(Vec::as_slice).unwrap_or(&[]);
    let ag_sub_ctxs = data
        .ag_sub_contexts
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let appts = data
        .ag_appointments
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let all_res = data
        .ag_all_reservations
        .get(&ag.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let ag_r = data.ag_rights.get(&ag.id);

    let sub_context_codes: Vec<Value> = ag_sub_ctxs
        .iter()
        .filter_map(|s| s.sub_context_code.as_ref().map(|c| Value::String(c.clone())))
        .collect();

    // Base `api_json` attributes in exact Rails `only:` order, then `methods: :sub_context_codes`!
    let mut h = Map::new();
    h.insert("id".into(), json!(ag.id));
    h.insert("created_at".into(), fmt_time(Some(ag.created_at)));
    h.insert("description".into(), opt_str(&ag.description));
    h.insert("end_at".into(), fmt_time(ag.end_at));
    h.insert(
        "max_appointments_per_participant".into(),
        ag.max_appointments_per_participant.map_or(Value::Null, |n| json!(n)),
    );
    h.insert(
        "min_appointments_per_participant".into(),
        ag.min_appointments_per_participant.map_or(Value::Null, |n| json!(n)),
    );
    h.insert(
        "participants_per_appointment".into(),
        ag.participants_per_appointment.map_or(Value::Null, |n| json!(n)),
    );
    h.insert("start_at".into(), fmt_time(ag.start_at));
    h.insert("title".into(), opt_str(&ag.title));
    h.insert("updated_at".into(), fmt_time(Some(ag.updated_at)));
    h.insert("workflow_state".into(), Value::String(ag.workflow_state.clone()));
    h.insert("participant_visibility".into(), opt_str(&ag.participant_visibility));
    h.insert("sub_context_codes".into(), Value::Array(sub_context_codes));

    h.insert("location_address".into(), opt_str(&ag.location_address));
    h.insert("location_name".into(), opt_str(&ag.location_name));

    if includes.iter().any(|i| i == "participant_count") {
        h.insert("participant_count".into(), json!(all_res.len()));
    }
    if includes.iter().any(|i| i == "reserved_times") {
        let user_code = format!("user_{viewer}");
        let mut rtimes: Vec<&CalendarEventRow> = all_res
            .iter()
            .filter(|r| r.context_code.as_deref() == Some(user_code.as_str()))
            .collect();
        rtimes.sort_by_key(|r| r.start_at);
        let rt_json: Vec<Value> = rtimes
            .into_iter()
            .map(|r| {
                let mut m = Map::new();
                m.insert("id".into(), json!(r.id));
                m.insert("start_at".into(), fmt_time(r.start_at));
                m.insert("end_at".into(), fmt_time(r.end_at));
                Value::Object(m)
            })
            .collect();
        h.insert("reserved_times".into(), Value::Array(rt_json));
    }

    let context_codes: Vec<Value> = ag_ctxs
        .iter()
        .filter_map(|c| c.context_code.as_ref().map(|s| Value::String(s.clone())))
        .collect();
    h.insert("context_codes".into(), Value::Array(context_codes.clone()));

    if includes.iter().any(|i| i == "all_context_codes") && ag_r.is_some_and(|r| r.manage) {
        h.insert("all_context_codes".into(), Value::Array(context_codes));
    }

    // `requiring_action?(user)`
    let requiring_action = match data.ag_participant.get(&ag.id) {
        None => false,
        Some(part) => match ag.min_appointments_per_participant {
            None => false,
            Some(min_req) => {
                let all_filled = match ag.participants_per_appointment {
                    None => false,
                    Some(limit) => {
                        let total_cap: i64 = appts
                            .iter()
                            .map(|a| {
                                let eff = if a.override_participants_per_appointment.unwrap_or(false) {
                                    a.participants_per_appointment.unwrap_or(limit)
                                } else {
                                    limit
                                };
                                i64::from(eff)
                            })
                            .sum();
                        (all_res.len() as i64) >= total_cap
                    }
                };
                if all_filled {
                    false
                } else {
                    let p_code = part.asset_string();
                    let mine = all_res
                        .iter()
                        .filter(|r| r.context_code.as_deref() == Some(p_code.as_str()))
                        .count();
                    (mine as i32) < min_req
                }
            }
        },
    };
    h.insert("requiring_action".into(), Value::Bool(requiring_action));

    let ag_first_context = data
        .ag_common_codes
        .get(&ag.id)
        .and_then(|codes| codes.first())
        .and_then(|c| ContextRef::parse(c).ok().flatten());

    if let Some(new_appts) = new_appointments {
        if !new_appts.is_empty() {
            let mut arr = Vec::with_capacity(new_appts.len());
            for ev in new_appts {
                arr.push(calendar_event_json(
                    ev,
                    data,
                    p,
                    Some(viewer),
                    domain_root,
                    origin,
                    &EventJsonOpts {
                        includes: &["child_events".to_string()],
                        excludes: &[],
                        appointment_group_id: Some(ag.id),
                        user_json_context: ag_first_context,
                        ..EventJsonOpts::default()
                    },
                )?);
            }
            h.insert("new_appointments".into(), Value::Array(arr));
        }
    }

    if includes.iter().any(|i| i == "appointments") {
        let effective_context = ag_first_context;
        let child_inc: Vec<String> = if includes.iter().any(|i| i == "child_events") {
            vec!["child_events".into()]
        } else {
            vec![]
        };
        let mut arr = Vec::new();
        for ev in appts {
            if !include_past_appointments && ev.end_at.is_some_and(|e| e <= now) {
                continue;
            }
            arr.push(calendar_event_json(
                ev,
                data,
                p,
                Some(viewer),
                domain_root,
                origin,
                &EventJsonOpts {
                    includes: &child_inc,
                    excludes: &[],
                    appointment_group_id: Some(ag.id),
                    effective_context,
                    user_json_context: effective_context,
                    for_scheduler: true,
                    ..EventJsonOpts::default()
                },
            )?);
        }
        h.insert("appointments".into(), Value::Array(arr));
    }

    h.insert("appointments_count".into(), json!(appts.len()));
    h.insert(
        "participant_type".into(),
        Value::String(ag_participant_type(ag_sub_ctxs).into()),
    );
    h.insert(
        "url".into(),
        Value::String(format!("{origin}/api/v1/appointment_groups/{}", ag.id)),
    );
    h.insert(
        "html_url".into(),
        Value::String(format!("{origin}/appointment_groups/{}", ag.id)),
    );
    if data.observer_ag_flag {
        h.insert(
            "allow_observer_signup".into(),
            Value::Bool(ag.allow_observer_signup),
        );
    }

    Ok(Value::Object(h))
}

/// `Api::V1::AccountCalendar#account_calendar_json`.
pub(crate) fn account_calendar_json(
    account: &AccountCalRow,
    can_create_events: bool,
    sub_account_count: Option<i64>,
) -> Value {
    let mut h = Map::new();
    h.insert("id".into(), json!(account.id));
    h.insert("name".into(), opt_str(&account.name));
    h.insert(
        "parent_account_id".into(),
        account.parent_account_id.map_or(Value::Null, |id| json!(id)),
    );
    h.insert("root_account_id".into(), json!(account.root_account_id));
    h.insert("visible".into(), Value::Bool(account.account_calendar_visible));
    h.insert(
        "auto_subscribe".into(),
        Value::Bool(account.account_calendar_subscription_type == "auto"),
    );
    h.insert("asset_string".into(), Value::String(format!("account_{}", account.id)));
    h.insert("type".into(), Value::String("account".into()));
    if let Some(cnt) = sub_account_count {
        h.insert("sub_account_count".into(), json!(cnt));
    }
    h.insert(
        "calendar_event_url".into(),
        Value::String(format!(
            "/accounts/{}/calendar_events/%7B%7B%20id%20%7D%7D",
            account.id
        )),
    );
    h.insert("can_create_calendar_events".into(), Value::Bool(can_create_events));
    h.insert(
        "create_calendar_event_url".into(),
        Value::String(format!("/accounts/{}/calendar_events", account.id)),
    );
    h.insert(
        "new_calendar_event_url".into(),
        Value::String(format!("/accounts/{}/calendar_events/new", account.id)),
    );
    Value::Object(h)
}

/// Port of `RruleHelper#rrule_to_natural_language` (English locale).
pub(crate) fn rrule_to_natural_language(rrule: &str) -> Option<String> {
    let stripped = rrule.strip_prefix("RRULE:").unwrap_or(rrule);
    let mut opts: HashMap<&str, &str> = HashMap::new();
    for pair in stripped.split(';') {
        if let Some((k, v)) = pair.split_once('=') {
            opts.insert(k, v);
        }
    }
    let interval: i64 = opts.get("INTERVAL")?.parse().ok()?;
    if interval <= 0 {
        return None;
    }
    let count = opts.get("COUNT").copied();
    let until = opts.get("UNTIL").copied();
    if count.is_none() && until.is_none() {
        return None;
    }
    if let Some(c) = count {
        let cn: i64 = c.parse().ok()?;
        if cn <= 0 || cn > 400 {
            return None;
        }
    }
    let until_fmt = match until {
        Some(u) => Some(format_rrule_until(u)?),
        None => None,
    };

    match *opts.get("FREQ")? {
        "DAILY" => {
            if let Some(times) = count {
                Some(if interval == 1 {
                    format!("Daily, {times} times")
                } else {
                    format!("Every {interval} days, {times} times")
                })
            } else {
                let u = until_fmt?;
                Some(if interval == 1 {
                    format!("Daily until {u}")
                } else {
                    format!("Every {interval} days until {u}")
                })
            }
        }
        "WEEKLY" => {
            if let Some(byday) = opts.get("BYDAY") {
                let days = byday_to_days(byday)?;
                if let Some(times) = count {
                    Some(if interval == 1 {
                        format!("Weekly on {days}, {times} times")
                    } else {
                        format!("Every {interval} weeks on {days}, {times} times")
                    })
                } else {
                    let u = until_fmt?;
                    Some(if interval == 1 {
                        format!("Weekly on {days} until {u}")
                    } else {
                        format!("Every {interval} weeks on {days} until {u}")
                    })
                }
            } else if let Some(times) = count {
                Some(if interval == 1 {
                    format!("Weekly, {times} times")
                } else {
                    format!("Every {interval} weeks, {times} times")
                })
            } else {
                let u = until_fmt?;
                Some(if interval == 1 {
                    format!("Weekly until {u}")
                } else {
                    format!("Every {interval} weeks until {u}")
                })
            }
        }
        "MONTHLY" => {
            if let Some(byday) = opts.get("BYDAY") {
                let parsed = parse_byday(byday)?;
                let days = parsed.iter().map(|(_, d)| *d).collect::<Vec<_>>().join(", ");
                let occ = parsed.first()?.0;
                if let Some(times) = count {
                    if occ == 0 {
                        Some(if interval == 1 {
                            format!("Monthly every {days}, {times} times")
                        } else {
                            format!("Every {interval} months on {days}, {times} times")
                        })
                    } else {
                        let ord = ordinalize(occ);
                        Some(if interval == 1 {
                            format!("Monthly on the {ord} {days}, {times} times")
                        } else {
                            format!("Every {interval} months on the {ord} {days}, {times} times")
                        })
                    }
                } else {
                    let u = until_fmt?;
                    if occ == 0 {
                        Some(if interval == 1 {
                            format!("Monthly every {days} until {u}")
                        } else {
                            format!("Every {interval} months on {days} until {u}")
                        })
                    } else {
                        let ord = ordinalize(occ);
                        Some(if interval == 1 {
                            format!("Monthly on the {ord} {days} until {u}")
                        } else {
                            format!("Every {interval} months on the {ord} {days} until {u}")
                        })
                    }
                }
            } else if let Some(bmd) = opts.get("BYMONTHDAY") {
                let days: Vec<&str> = bmd.split(',').collect();
                let joined = days.join(",");
                let single = days.len() == 1;
                if let Some(times) = count {
                    if single {
                        Some(if interval == 1 {
                            format!("Monthly on day {}, {times} times", days[0])
                        } else {
                            format!("Every {interval} months on day {}, {times} times", days[0])
                        })
                    } else {
                        Some(if interval == 1 {
                            format!("Monthly on days {joined}, {times} times")
                        } else {
                            format!("Every {interval} months on days {joined}, {times} times")
                        })
                    }
                } else {
                    let u = until_fmt?;
                    if single {
                        Some(if interval == 1 {
                            format!("Monthly on day {} until {u}", days[0])
                        } else {
                            format!("Every {interval} months on day {} until {u}", days[0])
                        })
                    } else {
                        Some(if interval == 1 {
                            format!("Monthly on days {joined} until {u}")
                        } else {
                            format!("Every {interval} months on days {joined} until {u}")
                        })
                    }
                }
            } else if let Some(times) = count {
                Some(if interval == 1 {
                    format!("Monthly, {times} times")
                } else {
                    format!("Every {interval} months, {times} times")
                })
            } else {
                let u = until_fmt?;
                Some(if interval == 1 {
                    format!("Monthly until {u}")
                } else {
                    format!("Every {interval} months until {u}")
                })
            }
        }
        "YEARLY" => {
            let month_num: usize = opts.get("BYMONTH")?.parse().ok()?;
            if !(1..=12).contains(&month_num) {
                return None;
            }
            const MONTHS: &[&str] = &[
                "", "January", "February", "March", "April", "May", "June",
                "July", "August", "September", "October", "November", "December",
            ];
            let month = MONTHS[month_num];
            if let Some(byday) = opts.get("BYDAY") {
                let parsed = parse_byday(byday)?;
                let days = parsed.iter().map(|(_, d)| *d).collect::<Vec<_>>().join(", ");
                let occ = parsed.first()?.0;
                if let Some(times) = count {
                    if occ == 0 || occ == 1 {
                        Some(if interval == 1 {
                            format!("Annually on the first {days} of {month}, {times} times")
                        } else {
                            format!("Every {interval} years on the first {days} of {month}, {times} times")
                        })
                    } else {
                        let ord = ordinalize(occ);
                        Some(if interval == 1 {
                            format!("Annually on the {ord} {days} of {month}, {times} times")
                        } else {
                            format!("Every {interval} years on the {ord} {days} of {month}, {times} times")
                        })
                    }
                } else {
                    let u = until_fmt?;
                    if occ == 0 || occ == 1 {
                        Some(if interval == 1 {
                            format!("Annually on the first {days} of {month} until {u}")
                        } else {
                            format!("Every {interval} years on the first {days} of {month} until {u}")
                        })
                    } else {
                        let ord = ordinalize(occ);
                        Some(if interval == 1 {
                            format!("Annually on the {ord} {days} of {month} until {u}")
                        } else {
                            format!("Every {interval} years on the {ord} {days} of {month} until {u}")
                        })
                    }
                }
            } else if let Some(bmd) = opts.get("BYMONTHDAY") {
                if bmd.contains(',') {
                    return None;
                }
                let day: u32 = bmd.parse().ok()?;
                let d = NaiveDate::from_ymd_opt(2024, month_num as u32, day)?;
                let short = d.format("%b %-d").to_string();
                if let Some(times) = count {
                    Some(if interval == 1 {
                        format!("Annually on {short}, {times} times")
                    } else {
                        format!("Every {interval} years on {short}, {times} times")
                    })
                } else {
                    let u = until_fmt?;
                    Some(if interval == 1 {
                        format!("Annually on {short} until {u}")
                    } else {
                        format!("Every {interval} years on {short} until {u}")
                    })
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn day_abbr(code: &str) -> Option<&'static str> {
    match code {
        "SU" => Some("Sun"),
        "MO" => Some("Mon"),
        "TU" => Some("Tue"),
        "WE" => Some("Wed"),
        "TH" => Some("Thu"),
        "FR" => Some("Fri"),
        "SA" => Some("Sat"),
        _ => None,
    }
}

fn byday_to_days(byday: &str) -> Option<String> {
    let parts: Option<Vec<&str>> = byday.split(',').map(|d| day_abbr(d.trim())).collect();
    Some(parts?.join(", "))
}

fn parse_byday(byday: &str) -> Option<Vec<(i32, &'static str)>> {
    byday
        .split(',')
        .map(|d| {
            let d = d.trim();
            if d.len() < 2 {
                return None;
            }
            let (prefix, suffix) = d.split_at(d.len() - 2);
            let abbr = day_abbr(suffix)?;
            let occ = if prefix.is_empty() {
                0
            } else {
                prefix.parse::<i32>().ok()?
            };
            Some((occ, abbr))
        })
        .collect()
}

fn format_rrule_until(raw: &str) -> Option<String> {
    let date_part = raw.split('T').next()?;
    if date_part.len() < 8 {
        return None;
    }
    let y: i32 = date_part[0..4].parse().ok()?;
    let m: u32 = date_part[4..6].parse().ok()?;
    let d: u32 = date_part[6..8].parse().ok()?;
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    Some(date.format("%b %-d, %Y").to_string())
}

fn ordinalize(n: i32) -> String {
    let abs = n.abs();
    let suffix = if (11..=13).contains(&(abs % 100)) {
        "th"
    } else {
        match abs % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}
