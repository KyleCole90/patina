//! `SectionsController#index` (`GET /api/v1/courses/:course_id/sections`)
//! on the shared section serializer.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::{Need, Rows, Unported};
use serde_json::Value;

use super::courses::{
    Outcome, Perm, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::ported;
use crate::AppState;
use crate::api::{self, Call, Fallback, Page};

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/courses/{course_id}/sections", ported(get(sections)))
}

async fn sections(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index(call, course, lang)).await
}

async fn index(call: Call, raw: String, lang: Option<String>) -> Outcome {
    let params = &call.params;
    if params.get("search_term").is_some_and(|t| !t.is_empty()) {
        return Err(Fallback("sections search_term"));
    }
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope { users: me.map(UserId).into_iter().collect(), courses: vec![CourseId(course.id)], ..Default::default() };
    let (allowed, roster) = Perm::load(&call, &scope)
        .await?
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let roster = can("read_roster") || can("view_all_grades") || can("manage_grades");
            (can("read") || roster, roster)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let includes = if roster { ruby_array(params, "include").unwrap_or_default() } else { vec![] };
    let all = db_sections(&call, course.id).await?;
    let (shown, link) = if params.get("all").is_some_and(|a| !a.is_empty()) {
        (&all[..], String::new())
    } else {
        let page = Page::from_params(params, all.len()).ok_or(Fallback("sections invalid page"))?;
        let base = format!("{}/api/v1/courses/{raw}/sections", call.origin);
        (page.slice(&all), page.link_header(&base, params))
    };
    let need = Need {
        sections: shown.to_vec(),
        section_counts: includes.iter().any(|i| i == "total_students" || i == "user_count"),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let body = Perm::load(&call, &rows.policy_scope(me, call.ctx.domain_root_account.id))
        .await?
        .ask(|p| {
            let v = view(&call, p, &rows);
            shown
                .iter()
                .map(|id| v.section_json(*id, &includes).map(Value::Object))
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn db_sections(call: &Call, course: i64) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    Ok(canvas_db::serializer_rows::active_sections(pool, course).await?.into_iter().map(|s| s.id).collect())
}
