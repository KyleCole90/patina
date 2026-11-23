//! HTML pages for `calendar`:
//! - `GET /calendar`, `GET /calendar2` (`CalendarsController#show`)
//! - `GET /appointment_groups/{id}/edit` (`AppointmentGroupsController#edit`)
//! - `CalendarEventsController` HTML actions (`new`, `edit`, `show`) -> named fallbacks.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::calendar_rows as cdb;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{ag_rights, parse_id};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

/// `GET /calendar` & `GET /calendar2`: currently falls back with named reason until
/// we wire `calendars/show.html.erb` + `extra_body_classes` / `head_extra` in `page/`.
pub async fn calendars_show(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, |_| async {
        Err(Fallback("calendars#show HTML page"))
    })
    .await
}

/// `GET /appointment_groups/:id/edit` (`AppointmentGroupsController#edit`).
pub async fn appointment_group_edit(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| appointment_group_edit_page(req, raw_id)).await
}

async fn appointment_group_edit_page(req: Req, raw_id: String) -> Result<Response, Fallback> {
    let id = parse_id(&raw_id)?;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    if cdb::multiple_shards(pool).await? {
        return Err(Fallback("multi-shard environment"));
    }
    let Some(ag) = cdb::appointment_group_by_id(pool, id).await? else {
        return Err(Fallback("appointment group not found HTML"));
    };
    let ag_ctxs = cdb::appointment_group_contexts_for_groups(pool, &[ag.id]).await?;
    let ag_subs = cdb::appointment_group_sub_contexts_for_groups(pool, &[ag.id]).await?;
    let course_ids: Vec<CourseId> = ag_ctxs
        .iter()
        .filter(|c| c.context_type.as_deref() == Some("Course"))
        .filter_map(|c| c.context_id.map(CourseId))
        .collect();

    let scope = GroupScope {
        users: vec![UserId(shell.user.id)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: course_ids,
        ..GroupScope::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let now = req.ctx.clock.now_naive();
    let allowed = flags
        .settle(&env, |features| {
            let p = Policy::new(&facts, features, now);
            ag_rights(&p, &ag, &ag_ctxs, &ag_subs, Some(UserId(shell.user.id)), false).update
        })
        .await?;
    if !allowed {
        return Err(Fallback("not authorized HTML"));
    }

    let mut js_env = Map::new();
    js_env.insert("APPOINTMENT_GROUP_ID".into(), json!(ag.id));
    js_env.insert(
        "CALENDAR".into(),
        json!({ "MAX_GROUP_CONVERSATION_SIZE": 100 }),
    );
    let title = format!("Edit {}", ag.title.as_deref().unwrap_or(""));
    let page = Page {
        title: Some(title),
        js_bundles: vec!["calendar_appointment_group_edit"],
        css_bundles: vec!["calendar_appointment_group_edit"],
        env: js_env,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

pub async fn calendar_event_new_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, |_| async {
        Err(Fallback("calendar_events#new rce_js_env HTML"))
    })
    .await
}

pub async fn calendar_event_edit_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, |_| async {
        Err(Fallback("calendar_events#edit rce_js_env HTML"))
    })
    .await
}

pub async fn calendar_event_show_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, |_| async {
        Err(Fallback("calendar_events#show HTML"))
    })
    .await
}
