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
use super::{Outcome, ensure_single_shard, parse_id, user_appointment_context_codes, user_manageable_appointment_context_codes};
use crate::AppState;
use crate::api::{self, Call, Fallback};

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
    let login = call.ctx.login.as_ref().ok_or(Fallback("page without a login"))?;
    if login.real.is_some() {
        return Err(Fallback("masquerading"));
    }
    if login.pseudonym.is_none() {
        return Err(Fallback("require_user without a pseudonym"));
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
    if call.params.has("context_codes") {
        return Err(Fallback("appointment_groups#web_index context_codes"));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let sc = user_appointment_context_codes(pool, me, false).await?;
    let ac = user_appointment_context_codes(pool, me, true).await?;
    let ids = cdb::reservable_appointment_group_ids(pool, &sc.primary, &sc.secondary, &ac.primary, &ac.secondary, false, now)
        .await?;
    let rows = cdb::appointment_groups_by_ids(pool, &ids).await?;
    // `.order(:start_at).first`: NULLs sort last; ties have no defined order
    let first = rows.iter().filter_map(|r| r.start_at).min();
    let start = match first {
        Some(min) => {
            if rows.iter().filter(|r| r.start_at == Some(min)).count() > 1 {
                return Err(Fallback("appointment groups tied on start_at"));
            }
            Some(min)
        }
        None if rows.len() > 1 => return Err(Fallback("appointment groups tied on start_at")),
        None => None,
    };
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
        return Err(Fallback("appointment group not found HTML"));
    };
    let (data, _perm) = load_render_data(&call, &[], &[ag.id], Some(me), &[]).await?;
    if !data.ag_rights.get(&ag.id).is_some_and(|r| r.read) {
        return Err(Fallback("not authorized HTML"));
    }
    if call.params.has("event_id") {
        return Err(Fallback("appointment_groups#web_show event_id"));
    }
    // `contexts_for_user(@current_user).first.id`
    let manageable = user_manageable_appointment_context_codes(&call, me).await?;
    let primary = user_appointment_context_codes(pool, me, true).await?.primary;
    let user_codes: Vec<&String> = primary.iter().chain(&manageable.full).chain(&manageable.limited).collect();
    let ag_ctxs = cdb::appointment_group_contexts_for_groups(pool, &[ag.id]).await?;
    let courses: Vec<i64> = ag_ctxs
        .iter()
        .filter(|c| c.context_code.as_ref().is_some_and(|code| user_codes.contains(&code)))
        .filter_map(|c| c.context_id)
        .collect();
    let course = match courses.as_slice() {
        [c] => *c,
        [] => return Err(Fallback("appointment group without a context for the user")),
        _ => return Err(Fallback("appointment group in several of the user's courses")),
    };
    if cdb::courses_by_ids(pool, &[course]).await?.is_empty() {
        return Err(Fallback("appointment group course row"));
    }
    let start = ag.start_at.ok_or(Fallback("appointment group without start_at"))?;
    let view_start = user_tz(&call, me).await?.utc_to_local(start).format("%Y-%m-%d").to_string();
    let mut opts = Map::new();
    opts.insert("view_name".into(), json!("agenda"));
    opts.insert("view_start".into(), json!(view_start));
    if !calendar_web_rows::has_reservation(pool, ag.id, me).await? {
        opts.insert("find_appointment".into(), json!(format!("course_{course}")));
    }
    redirect(&call, "", &calendar_fragment(&opts))
}
