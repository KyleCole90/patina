//! JSON serializers for `calendar`:
//! - `Api::V1::CalendarEvent#calendar_event_json`
//! - `Api::V1::CalendarEvent#appointment_group_json`
//! - `Api::V1::AccountCalendar#account_calendar_json`
//! - `RruleHelper#rrule_to_natural_language`

pub use canvas_web_core::routes::calendar::json::*;

use canvas_db::calendar_rows::{AccountCalRow, AppointmentGroupRow, CalendarEventRow};
use canvas_policy::Policy;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{ContextRef, ag_participant_type};
use crate::api::Fallback;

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
    h.insert("id".into(), json!(canvas_web_core::routes::calendar::json::rendered_id(ag.id)));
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
        // `request_shard.activate { group.contexts.map(&:asset_string) }`
        .filter_map(|c| {
            let (kind, id) = (c.context_type.as_deref()?, c.context_id?);
            Some(Value::String(format!("{}_{id}", canvas_web_core::inflector::underscore(kind))))
        })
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
            if !include_past_appointments && ev.end_at.is_some_and(|e| e <= now.into()) {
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
        Value::String(format!("{origin}/api/v1/appointment_groups/{}", canvas_web_core::routes::calendar::json::rendered_param(ag.id))),
    );
    h.insert(
        "html_url".into(),
        Value::String(format!("{origin}/appointment_groups/{}", canvas_web_core::routes::calendar::json::rendered_id(ag.id))),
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
