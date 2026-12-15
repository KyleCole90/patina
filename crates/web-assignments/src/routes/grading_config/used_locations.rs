//! `GradingSchemesJsonController#used_locations`, `#used_locations_for_course`
//! and `#account_used_locations`: where a scheme the account can manage is used.

use canvas_db::grading_config_rows as rows;
use serde_json::{Value, json};

use super::context::{Context, Meta, Outcome, Perms, finish, not_found, unauthorized_for};
use super::standards::{Render, find_by_param, scheme_scope};
use crate::api::{self, Call, Fallback, Page};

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
    let include_archived = call.params.get("include_archived") == Some("true");
    let Some(scope) = scheme_scope(&r, call, ctx, include_archived, true).await? else {
        return not_found(call, ctx);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some((s, _)) = find_by_param(call, rows::standards(pool, &scope).await?, raw)? else {
        return not_found(call, ctx);
    };
    if !r.manage(&s).await? {
        return unauthorized_for(call, meta, ctx, None);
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
    let res = match link.filter(|l| !l.is_empty()) {
        Some(link) => api::with_link(call.json(body), &link),
        None => call.json(body),
    };
    Ok(finish(call, meta, res))
}

/// `Api.paginate(..., per_page: 50)`: the page param, a fixed page size.
fn page(call: &Call, total: usize) -> Result<Page, Fallback> {
    let mut page = Page::from_params(&call.params, total).ok_or(Fallback::INVALID_PAGE)?;
    page.per_page = PER_PAGE;
    Ok(page)
}
