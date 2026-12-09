//! `GET /eportfolios/:eportfolio_id/entries/:entry_id/submissions/:id`
//! (`eportfolio_entries#submission`): `submissions/show_preview` in the
//! eportfolio layout, with the submission's course as `@context`.
//!
//! Rust renders the URL and no-submission shapes; text, uploads, quizzes,
//! media, discussions and URL snapshots go to Rails.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::eportfolios as store;
use canvas_db::submissions_rows as sdb;
use serde_json::Map;

use super::Env;
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, Page, Req, Shell};
use crate::routes::submissions::previews::{PreviewMode, render_preview_body};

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

struct View {
    course_id: i64,
    title: String,
    mode: PreviewMode,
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
    let view = load(&call, &ep, &entry, &sub, &path).await;
    let Call { ctx, params, .. } = call;
    let mut req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    req.ctx.localized = true;
    match view {
        Err(f) if f.0 == Fallback::NOT_FOUND.0 => super::not_found_after_rce(&req, &headers, true).await,
        view => render(&req, view?).await,
    }
}

async fn load(
    call: &Call,
    raw_ep: &str,
    raw_entry: &str,
    raw_sub: &str,
    path: &str,
) -> Result<View, Fallback> {
    // Rails redirects a logged-out request to the login page, even for a public portfolio
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let mut e = Env::new(call, false, false).await?;
    // `get_eportfolio`: `Eportfolio.active.find`
    let id = e.local_id(raw_ep)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    e.session_ep_ids = Some(super::session_eportfolio_ids(call)?.1);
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
        return Err(Fallback("eportfolio submission outside a course"));
    }
    let asg = sdb::find_preview_assignment(e.pool, course_id, asg_id)
        .await?
        .ok_or(Fallback("eportfolio submission assignment"))?;
    let sub = sdb::find_preview_submission_by_user(e.pool, asg.id, ep.user_id)
        .await?
        .filter(|s| s.id == sub_id)
        .ok_or(Fallback("eportfolio submission row"))?;
    // the branch order of `submissions/show_preview.html.erb`
    if asg.submission_types.as_deref() == Some("discussion_topic") {
        return Err(Fallback("eportfolio submission discussion"));
    }
    let mode = match sub.submission_type.as_deref().unwrap_or("") {
        "online_url" => {
            if sub.processed.unwrap_or(false) && sub.attachment_id.is_some() {
                return Err(Fallback("eportfolio submission url snapshot"));
            }
            // `link_to nil, nil` links to the current path
            PreviewMode::OnlineUrl(sub.url.clone().unwrap_or_else(|| path.to_string()))
        }
        "" if matches!(asg.submission_types.as_deref(), Some("on_paper" | "external_tool")) => PreviewMode::NoPreviewAvailable,
        "" => PreviewMode::NoSubmission,
        _ => return Err(Fallback("submissions/show_preview HTML template")),
    };
    Ok(View { course_id, title: asg.title.unwrap_or_default(), mode })
}

async fn render(req: &Req, v: View) -> Result<Response, Fallback> {
    let shell = Shell::load(req).await?;
    let pool = req.ctx.app.db.default_pool();
    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::None,
            account_chain: None,
        },
    )
    .await?;
    let l = shell.locale.as_str();
    let preview_t = crate::i18n::t_inferred(l, "Submission Preview", &[]);
    let page = Page {
        // `use_new_math_equation_handling?` is false in `eportfolio_entries`
        legacy_math: true,
        title: Some(crate::i18n::join_title(l, &[&v.title, &preview_t])),
        js_bundles: vec!["submissions_show_preview_asset_report_status"],
        css_bundles: vec!["submission"],
        env,
        context_asset: Some(format!("course_{}", v.course_id)),
        content: render_preview_body(&v.mode, l)?,
        no_headers: true,
        ..Page::default()
    };
    page::render(req, &shell, page).await
}
