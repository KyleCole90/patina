//! `GradingSchemesJsonController#used_locations`, `#used_locations_for_course`
//! and `#account_used_locations`: where a scheme the account can manage is used.

use axum::http::{HeaderValue, header};
use canvas_db::grading_config_rows as rows;
use serde_json::{Value, json};

use super::context::{Context, Meta, Outcome, Perms, finish, not_found, unauthorized};
use super::standards::{Render, find_by_param};
use crate::api::{Call, Fallback, Page};

const PER_PAGE: i64 = 50;

#[derive(Clone, Copy, Debug)]
pub enum Used {
    Courses,
    CourseAssignments,
    Accounts,
}

pub async fn used(call: &Call, meta: &Meta, ctx: &Context, which: Used, raw: &str) -> Outcome {
    let mut perms = Perms::load(call, ctx).await?;
    let mut r = Render::new(call, &mut perms, ctx).await?;
    if call.params.get("assignment_id").is_some() {
        return Err(Fallback("used locations with assignment_id"));
    }
    let include_archived = call.params.get("include_archived") == Some("true");
    let scope = r.scope_for_context(include_archived, true).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(s) = find_by_param(rows::standards(pool, &scope).await?, raw)? else {
        return not_found(call, ctx);
    };
    if !r.manage(&s).await? {
        return Ok(finish(call, meta, unauthorized(call)));
    }
    let base = format!("/accounts/{}/grading_schemes/{}", ctx.id(), s.id);
    let (body, link) = match which {
        Used::Accounts => {
            let list = rows::accounts_using(pool, s.id).await?;
            (Value::Array(list.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect()), None)
        }
        Used::Courses => {
            let list = rows::courses_using(pool, s.id, call.ctx.clock.now_naive()).await?;
            let page = page(call, list.len())?;
            let link = page.link_header(&format!("{base}/used_locations"), &call.params);
            let items = page
                .slice(&list)
                .iter()
                .map(|(id, name, concluded, with)| {
                    json!({"id": id, "name": name, "concluded?": concluded, "with_assignments": with, "assignments": []})
                })
                .collect();
            (Value::Array(items), Some(link))
        }
        Used::CourseAssignments => {
            let course_id = ctx.id();
            let list = rows::course_assignments_using(pool, s.id, course_id).await?;
            let page = page(call, list.len())?;
            let link = page.link_header(&format!("{base}/used_locations/{course_id}"), &call.params);
            let items = page.slice(&list).iter().map(|(id, title)| json!({"id": id, "title": title})).collect();
            (Value::Array(items), Some(link))
        }
    };
    let mut res = call.json(body);
    if let Some(link) = link.filter(|l| !l.is_empty()) {
        res.headers_mut().insert(header::LINK, HeaderValue::from_str(&link).map_err(|_| Fallback("link header"))?);
    }
    Ok(finish(call, meta, res))
}

/// `Api.paginate(..., per_page: 50)`: the page param, a fixed page size.
fn page(call: &Call, total: usize) -> Result<Page, Fallback> {
    let mut page = Page::from_params(&call.params, total).ok_or(Fallback::INVALID_PAGE)?;
    page.per_page = PER_PAGE;
    Ok(page)
}
