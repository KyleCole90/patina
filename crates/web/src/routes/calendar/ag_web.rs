//! `AppointmentGroupsController#web_index` and `#web_show`: the HTML
//! `/appointment_groups` and `/appointment_groups/:id` redirect into
//! `/calendar2` with a hex-encoded JSON fragment (`calendar_fragment`).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows as cdb;
use canvas_db::calendar_web_rows;
use serde_json::{Map, Value, json};

use super::events_api::load_render_data;
use super::tz::CalTz;
use super::{
    Outcome, calendar_event_grants, ensure_single_shard, parse_id, user_appointment_context_codes,
    user_manageable_appointment_context_codes,
};
use crate::AppState;
use crate::api::params::Param;
use crate::api::{self, Call, Fallback};
use canvas_policy::ids::UserId;

pub async fn web_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, web_index_action).await
}

pub async fn web_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| web_show_action(call, id)).await
}

/// `opts.to_json.unpack("H*")`, used as the URL anchor.
fn calendar_fragment(opts: &Map<String, Value>) -> String {
    Value::Object(opts.clone()).to_string().bytes().map(|b| format!("{b:02x}")).collect()
}

async fn user_tz(call: &Call, user_id: i64) -> Result<CalTz, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user = cdb::users_by_ids(pool, &[user_id]).await?.pop();
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    CalTz::for_request(
        user.as_ref().and_then(|u| u.time_zone.as_deref()),
        root.as_ref().and_then(|r| r.default_time_zone.as_deref()),
    )
}

/// Checks `require_user` can't refuse and that the page is a plain GET.
fn viewer(call: &Call) -> Result<i64, Fallback> {
    let login = call.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?;
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(login.user.id)
}

fn redirect(call: &Call, query: &str, anchor: &str) -> Outcome {
    let mut res = crate::redirect::found(&format!("{}/calendar2{query}#{anchor}", call.origin));
    *res.status_mut() = StatusCode::FOUND;
    Ok(crate::routes::auth::login_redirect::no_cache(res))
}

async fn web_index_action(call: Call) -> Outcome {
    let me = viewer(&call)?;
    ensure_single_shard(&call).await?;
    let restrict: Option<Vec<&str>> = match call.params.value("context_codes") {
        None | Some(Param::Null) => None,
        Some(Param::List(items)) => Some(items.iter().filter_map(Param::text).collect()),
        Some(other) => {
            let ty = match other {
                Param::Str(_) => "String",
                Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
                Param::Num(_) => "Integer",
                Param::Bool(true) => "TrueClass",
                Param::Bool(false) => "FalseClass",
                Param::Hash(_) => "ActionController::Parameters",
                Param::Null | Param::List(_) => unreachable!(),
            };
            return Err(Fallback::raised(
                "TypeError",
                format!("no implicit conversion of {ty} into Array"),
            ));
        }
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut sc = user_appointment_context_codes(pool, me, false).await?;
    let mut ac = user_appointment_context_codes(pool, me, true).await?;
    if let Some(codes) = &restrict {
        sc.primary.retain(|c| codes.contains(&c.as_str()));
        ac.primary.retain(|c| codes.contains(&c.as_str()));
    }
    let ids = cdb::reservable_appointment_group_ids(pool, &sc.primary, &sc.secondary, &ac.primary, &ac.secondary, false, now)
        .await?;
    let rows = cdb::appointment_groups_by_ids(pool, &ids).await?;
    // `.order(:start_at).first` only reads `group&.start_at`, so ties share the same value.
    let start = rows.iter().filter_map(|r| r.start_at).min();
    let view_start = match start {
        Some(s) => json!(user_tz(&call, me).await?.utc_to_local(s).format("%Y-%m-%d").to_string()),
        None => Value::Null,
    };
    let mut opts = Map::new();
    opts.insert("view_name".into(), json!("agenda"));
    opts.insert("view_start".into(), view_start);
    redirect(&call, "", &calendar_fragment(&opts))
}

async fn web_show_action(call: Call, raw_id: String) -> Outcome {
    let me = viewer(&call)?;
    ensure_single_shard(&call).await?;
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    // `before_action :get_appointment_group`: `@context = @group.contexts_for_user(@current_user).first`
    let manageable = user_manageable_appointment_context_codes(&call, me).await?;
    let primary = user_appointment_context_codes(pool, me, true).await?.primary;
    let user_codes: Vec<&String> = primary.iter().chain(&manageable.full).chain(&manageable.limited).collect();
    let ag_ctxs = cdb::appointment_group_contexts_for_groups(pool, &[ag.id]).await?;
    let course_ids: Vec<i64> = ag_ctxs
        .iter()
        .filter(|c| c.context_code.as_ref().is_some_and(|code| user_codes.contains(&code)))
        .filter_map(|c| c.context_id)
        .collect();
    let first_course = cdb::course_ids_heap_order(pool, &course_ids).await?.into_iter().next();

    let (data, _perm) = load_render_data(&call, &[], &[ag.id], Some(me), &[]).await?;
    if !data.ag_rights.get(&ag.id).is_some_and(|r| r.read) {
        let at = match first_course {
            Some(cid) => crate::page::error_pages::ErrorAt {
                no_badge: true,
                ..crate::page::error_pages::ErrorAt::new("Course", cid, None)
            },
            None => crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() },
        };
        return Err(Fallback::unauthorized_at(at));
    }
    let Some(course) = first_course else {
        return Err(Fallback::nil_method("id"));
    };
    let note_course_ctx = || {
        crate::after_write::note_context("Course", course);
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            no_badge: true,
            ..crate::page::error_pages::ErrorAt::new("Course", course, None)
        });
    };

    let has_event_id = call.params.value("event_id").is_some_and(|p| !matches!(p, Param::Null));
    let needs_appointment = !has_event_id && !calendar_web_rows::has_reservation(pool, ag.id, me).await?;
    let mut opts = Map::new();
    if needs_appointment {
        let Some(start) = ag.start_at else {
            note_course_ctx();
            return Err(Fallback::nil_method("strftime"));
        };
        let view_start = user_tz(&call, me).await?.utc_to_local(start).format("%Y-%m-%d").to_string();
        opts.insert("view_name".into(), json!("agenda"));
        opts.insert("view_start".into(), json!(view_start));
        opts.insert("find_appointment".into(), json!(format!("course_{course}")));
        redirect(&call, "", &calendar_fragment(&opts))
    } else {
        let mut event = if let Some(p) = call.params.value("event_id") {
            let eid = match p {
                Param::Str(s) => canvas_core::id::GlobalId::parse(s).map(|g| g.0).or_else(|| {
                    crate::api::raised::ar_integer(p).and_then(|n| i64::try_from(n).ok())
                }),
                other => crate::api::raised::ar_integer(other).and_then(|n| i64::try_from(n).ok()),
            };
            match eid {
                Some(eid) => cdb::calendar_event_by_id(pool, eid).await?,
                None => None,
            }
        } else {
            None
        };
        // `event = event.parent_event if event&.user && event.user != @current_user`
        if let Some(ev) = &event {
            if let Some(uid) = ev.user_id {
                if uid != me && !cdb::users_by_ids(pool, &[uid]).await?.is_empty() {
                    event = match ev.parent_calendar_event_id {
                        Some(pid) => cdb::calendar_event_by_id(pool, pid).await?,
                        None => None,
                    };
                }
            }
        }
        // `event = nil unless event&.grants_right?(@current_user, :read)`
        if let Some(ev) = &event {
            let (ev_data, mut perm) = load_render_data(&call, &[ev.clone()], &[], Some(me), &[]).await?;
            let can_read = perm
                .ask(|p| {
                    let parent = ev
                        .parent_calendar_event_id
                        .and_then(|pid| ev_data.parent_events.get(&pid));
                    let ag_id = if let Some(pe) = parent {
                        (pe.context_type == "AppointmentGroup").then_some(pe.context_id)
                    } else {
                        (ev.context_type == "AppointmentGroup").then_some(ev.context_id)
                    };
                    let ag_r = ag_id.and_then(|aid| ev_data.ag_rights.get(&aid));
                    let has_children = ev_data.child_events.get(&ev.id).is_some_and(|v| !v.is_empty());
                    calendar_event_grants(p, ev, parent, has_children, Some(UserId(me)), "read", ag_r)
                })
                .await?;
            if !can_read {
                event = None;
            }
        }
        let Some(start) = event.as_ref().map(|e| e.start_at).unwrap_or(ag.start_at) else {
            note_course_ctx();
            return Err(Fallback::nil_method("strftime"));
        };
        let view_start = user_tz(&call, me).await?.utc_to_local(start).format("%Y-%m-%d").to_string();
        if let Some(ev) = event {
            opts.insert("view_name".into(), json!("month"));
            opts.insert("view_start".into(), json!(view_start));
            redirect(&call, &format!("?event_id={}", ev.id), &calendar_fragment(&opts))
        } else {
            opts.insert("view_name".into(), json!("agenda"));
            opts.insert("view_start".into(), json!(view_start));
            redirect(&call, "", &calendar_fragment(&opts))
        }
    }
}
