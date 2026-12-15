//! `GET /eportfolios/:eportfolio_id/entries/:entry_id/submissions/:id`
//! (`eportfolio_entries#submission`): `submissions/show_preview` in the
//! eportfolio layout, with the submission's course as `@context`.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::eportfolios as store;
use canvas_db::submissions_rows as sdb;

use super::Env;
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::{self, Req};
use crate::routes::submissions::previews::portfolio_preview;

pub(super) async fn html_submission(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let get = |i: usize| params.get(i).map(|(_, v)| v.clone()).unwrap_or_default();
    let (ep, entry, sub) = (get(0), get(1), get(2));
    let headers = req.headers().clone();
    page::serve(app, req, move |r| submission_page(r, ep, entry, sub, headers)).await
}

async fn submission_page(
    req: Req,
    ep: String,
    entry: String,
    sub: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call, &ep, &entry, &sub).await;
    let Call { ctx, params, .. } = call;
    let mut req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    req.ctx.localized = true;
    match view {
        Err(f) if f.0 == Fallback::NOT_FOUND.0 => super::not_found_after_rce(&req, &headers, true).await,
        Err(f) if f.0 == Fallback::UNAUTHORIZED.0 => super::unauthorized_after_rce(&req, &headers, true).await,
        Ok((assignment, submission)) => portfolio_preview(req, assignment, submission).await,
        Err(f) => Err(f),
    }
}

async fn load(
    call: &Call,
    raw_ep: &str,
    raw_entry: &str,
    raw_sub: &str,
) -> Result<(sdb::PreviewAssignmentRow, sdb::PreviewSubmissionRow), Fallback> {
    // Rails redirects a logged-out request to the login page, even for a public portfolio
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let e = Env::new(call, false, false).await?;
    // `get_eportfolio`: `Eportfolio.active.find`
    let id = e.local_id(raw_ep)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        // `render_unauthorized_action` with no `@context`
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, login_no_store: true, ..Default::default() }));
    }
    let entry_id = e.local_id(raw_entry)?;
    if store::find_entry(e.pool, ep.id, entry_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let sub_id = e.local_id(raw_sub)?;
    let Some((asg_id, context_type, course_id)) = store::owner_submission_assignment(e.pool, ep.user_id, sub_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if context_type != "Course" {
        // `belongs_to :context, polymorphic: [:course]` validates the type
        return Err(Fallback::raised("NameError", format!("uninitialized constant {context_type}")));
    }
    let asg = sdb::find_preview_assignment(e.pool, course_id, asg_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let sub = sdb::find_preview_submission_by_user(e.pool, asg.id, ep.user_id)
        .await?
        .filter(|s| s.id == sub_id)
        .ok_or(Fallback::NOT_FOUND)?;
    Ok((asg, sub))
}
