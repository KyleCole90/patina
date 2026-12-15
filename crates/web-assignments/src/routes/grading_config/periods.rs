//! `GradingPeriodsController#index` and `#show` for courses, and
//! `GradingPeriodSetsController#index`, with `GradingPeriodSerializer`,
//! `GradingPeriodSetSerializer`, and both models' `set_policy`.

use axum::http::StatusCode;
use canvas_db::grading_config_rows::{self as rows, Group, Period, PeriodsOf};
use serde_json::{Map, Value, json};

use super::context::{Context, Kind, On, Outcome, Perms, render_json_unauthorized, unauthorized};
use crate::api::{self, ApiError, Call, Fallback, Page};

/// `GradingPeriodGroup#rights_status`, in `set_policy` order.
pub(super) struct GroupRights {
    pub read: bool,
    pub update: bool,
    pub delete: bool,
    pub create: bool,
}

/// `GradingPeriodGroup#set_policy`.
pub(super) async fn group_rights(perms: &mut Perms<'_>, g: &Group) -> Result<GroupRights, Fallback> {
    // `course || root_account`
    let owner = match (g.course_id, g.account_id) {
        (Some(c), _) => On::Course(c),
        (None, Some(a)) => On::Account(a),
        (None, None) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'grants_right?' for nil".into(),
            ));
        }
    };
    let read = perms.grants(owner, "read").await?
        || g.account_id.is_some_and(|a| perms.associated(a));
    let manage = perms.grants(owner, "manage").await?;
    let create = match g.account_id {
        Some(a) => perms.grants(On::Account(a), "manage").await?,
        None => false,
    };
    Ok(GroupRights { read, update: manage, delete: manage, create })
}

/// `GradingPeriodSerializer`: every id a string, the period's rights
/// (read, create, update, delete: its group's).
pub(super) fn period_json(p: &Period, g: &GroupRights, now: chrono::NaiveDateTime) -> Result<Value, Fallback> {
    let close = p.close_date.unwrap_or(p.end_date);
    let t = |d: chrono::NaiveDateTime| api::json::time(d.and_utc());
    Ok(json!({
        "id": p.id.to_string(),
        "grading_period_group_id": p.grading_period_group_id.to_string(),
        "start_date": t(p.start_date),
        "end_date": t(p.end_date),
        "close_date": t(close),
        "weight": p.weight,
        "title": p.title,
        "permissions": {"read": g.read, "create": g.create, "update": g.update, "delete": g.delete},
        "is_closed": now > close,
    }))
}

pub(super) fn set_json(g: &Group, periods: Vec<Value>, rights: &GroupRights) -> Value {
    json!({
        "id": g.id.to_string(),
        "title": g.title,
        "weighted": g.weighted,
        "display_totals_for_all_grading_periods": g.display_totals_for_all_grading_periods,
        "account_id": g.account_id.map(|a| a.to_string()),
        "course_id": g.course_id.map(|c| c.to_string()),
        "grading_periods": periods,
        "permissions": {"read": rights.read, "update": rights.update, "delete": rights.delete, "create": rights.create},
        "created_at": api::json::time(g.created_at.and_utc()),
    })
}

/// `Api.jsonapi_meta`'s `pagination` hash for an ordinal page.
fn jsonapi_pagination(page: &Page, base: &str, params: &api::Params) -> Value {
    let mut meta = Map::new();
    meta.insert("per_page".into(), json!(page.per_page));
    let links = page.links(base, params);
    for (rel, link) in &links {
        meta.insert((*rel).into(), json!(link));
    }
    meta.insert("page".into(), json!(page.current as i64));
    if let Some((_, current)) = links.iter().find(|(r, _)| *r == "current") {
        let template = match current.find("page=") {
            Some(at) => {
                let digits = current[at + 5..].bytes().take_while(u8::is_ascii_digit).count();
                format!("{}page={{page}}{}", &current[..at], &current[at + 5 + digits..])
            }
            None => current.clone(),
        };
        meta.insert("template".into(), json!(template));
    }
    meta.insert("count".into(), json!(page.total));
    meta.insert("page_count".into(), json!(page.last() as i64));
    Value::Object(meta)
}

/// `GET /api/v1/courses/:course_id/grading_periods`
pub async fn course_index(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Course(course) = &ctx.kind else { unreachable!("course route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(On::Course(course.id), "read").await? {
        return Ok(unauthorized(call));
    }
    let pool = call.ctx.app.db.default_pool();
    let periods = for_course(pool, course).await?;
    let read_only = match periods.first() {
        Some(p) => group(pool, p.grading_period_group_id).await?.account_id.is_some(),
        None => false,
    };
    let Some(page) = Page::from_params(&call.params, periods.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for p in page.slice(&periods) {
        let g = group(pool, p.grading_period_group_id).await?;
        out.push(period_json(p, &group_rights(&mut perms, &g).await?, now)?);
    }
    let base = format!("{}/api/v1/courses/{}/grading_periods", call.origin, course.id);
    let mut pagination = jsonapi_pagination(&page, &base, &call.params);
    let meta = json!({"pagination": pagination.take(), "primaryCollection": "grading_periods"});
    let body = json!({
        "grading_periods": out,
        "meta": meta,
        "can_create_grading_periods": false,
        "grading_periods_read_only": read_only,
    });
    Ok(api::with_link(call.json(body), &page.link_header(&base, &call.params)))
}

/// `serialize_json_api(paginate_for(periods))` for a course's periods, all
/// in one group with `rights`.
pub(super) fn paginated_json(
    call: &Call,
    page: &Page,
    periods: &[Period],
    rights: &GroupRights,
    course_id: i64,
    now: chrono::NaiveDateTime,
) -> Outcome {
    let out = periods.iter().map(|p| period_json(p, rights, now)).collect::<Result<Vec<_>, _>>()?;
    let base = format!("{}/api/v1/courses/{}/grading_periods", call.origin, course_id);
    let mut pagination = jsonapi_pagination(page, &base, &call.params);
    let body = json!({
        "grading_periods": out,
        "meta": {"pagination": pagination.take(), "primaryCollection": "grading_periods"},
    });
    Ok(api::with_link(call.json(body), &page.link_header(&base, &call.params)))
}

/// `GET /api/v1/accounts/:account_id/grading_periods`:
/// `@context.grading_periods.active.order(:start_date)`, through every
/// group the account owns.
pub async fn account_index(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    if !perms.grants(On::Account(account.id), "read").await? {
        return Ok(unauthorized(call));
    }
    let pool = call.ctx.app.db.default_pool();
    let periods = rows::active_periods(pool, PeriodsOf::Account(account.id), true).await?;
    let Some(page) = Page::from_params(&call.params, periods.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for p in page.slice(&periods) {
        let g = group(pool, p.grading_period_group_id).await?;
        out.push(period_json(p, &group_rights(&mut perms, &g).await?, now)?);
    }
    // `index_permissions`
    let can_create = account.is_root() && perms.grants(On::Account(account.id), "manage").await?;
    let base = format!("{}/api/v1/accounts/{}/grading_periods", call.origin, account.id);
    let mut pagination = jsonapi_pagination(&page, &base, &call.params);
    let meta = json!({"pagination": pagination.take(), "primaryCollection": "grading_periods"});
    let body = json!({
        "grading_periods": out,
        "meta": meta,
        "can_create_grading_periods": can_create,
        "grading_periods_read_only": false,
    });
    Ok(api::with_link(call.json(body), &page.link_header(&base, &call.params)))
}

/// `GET /api/v1/courses/:course_id/grading_periods/:id`
pub async fn course_show(call: &Call, ctx: &Context, raw_id: &str) -> Outcome {
    let Kind::Course(course) = &ctx.kind else { unreachable!("course route") };
    let pool = call.ctx.app.db.default_pool();
    // `GradingPeriod.for(@context).find_by(id:)`, else a routing 404
    let id = api::find::where_id(api::format::api_id(raw_id)?);
    let Some(p) = for_course(pool, course).await?.into_iter().find(|p| Some(p.id) == id) else {
        return super::context::routing_not_found(call);
    };
    let mut perms = Perms::load(call, ctx).await?;
    let g = group(pool, p.grading_period_group_id).await?;
    let rights = group_rights(&mut perms, &g).await?;
    if !rights.read {
        return Ok(unauthorized(call));
    }
    let body = json!({"grading_periods": [period_json(&p, &rights, call.ctx.clock.now_naive())?], "meta": {}});
    Ok(call.json(body))
}

/// `GradingPeriod.for(course)`: the course's own active periods, else its
/// term's, by start date.
async fn for_course(pool: &canvas_db::PgPool, course: &rows::Course) -> Result<Vec<Period>, Fallback> {
    let own = rows::active_periods(pool, PeriodsOf::Course(course.id), false).await?;
    if !own.is_empty() {
        return Ok(rows::active_periods(pool, PeriodsOf::Course(course.id), true).await?);
    }
    Ok(match rows::term_group(pool, course.enrollment_term_id).await? {
        Some(g) => rows::active_periods(pool, PeriodsOf::Group(g), true).await?,
        None => vec![],
    })
}

async fn group(pool: &canvas_db::PgPool, id: i64) -> Result<Group, Fallback> {
    rows::group(pool, id).await?.ok_or_else(|| {
        Fallback::raised("NoMethodError", "undefined method 'rights_status' for nil".into())
    })
}

/// `GET /api/v1/accounts/:account_id/grading_period_sets`
pub async fn sets_index(call: &Call, ctx: &Context) -> Outcome {
    let Kind::Account(account) = &ctx.kind else { unreachable!("account route") };
    let mut perms = Perms::load(call, ctx).await?;
    // `check_read_rights`
    if !perms.grants(On::Account(account.id), "read").await? {
        return Ok(render_json_unauthorized(call));
    }
    let pool = call.ctx.app.db.default_pool();
    // `GradingPeriodGroup.for(account)`: the root account's active sets
    let root = ctx.chain.last().map(|a| a.root_id()).unwrap_or(account.id);
    let root = if account.is_root() { account.id } else { root };
    let sets = rows::account_groups(pool, root).await?;
    let Some(page) = Page::from_params(&call.params, sets.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for g in page.slice(&sets) {
        let rights = group_rights(&mut perms, g).await?;
        let mut periods = Vec::new();
        for p in rows::group_active_periods(pool, g.id).await? {
            periods.push(period_json(&p, &rights, now)?);
        }
        out.push(json!({
            "id": g.id.to_string(),
            "title": g.title,
            "weighted": g.weighted,
            "display_totals_for_all_grading_periods": g.display_totals_for_all_grading_periods,
            "account_id": g.account_id.map(|a| a.to_string()),
            "course_id": g.course_id.map(|c| c.to_string()),
            "grading_periods": periods,
            "permissions": {"read": rights.read, "update": rights.update, "delete": rights.delete, "create": rights.create},
            "created_at": api::json::time(g.created_at.and_utc()),
        }));
    }
    let base = format!("{}/api/v1/accounts/{}/grading_period_sets", call.origin, account.id);
    let body = json!({
        "grading_period_sets": out,
        "meta": {"pagination": jsonapi_pagination(&page, &base, &call.params)},
    });
    Ok(api::with_link(call.json(body), &page.link_header(&base, &call.params)))
}
