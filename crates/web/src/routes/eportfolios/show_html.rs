//! `GET /eportfolios/:id` as HTML (`eportfolios#show`, `show.html.erb`).
//!
//! Serves the owner dashboard, category and entry views.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::eportfolios::{self as store, OwnerFile};
use serde_json::{Map, json};

use super::{Env, EportfolioRow};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, Crumb, Page, Req, Shell};
use crate::redirect::html_escape as h;
use crate::routes::auth::session_cookie::SessionHash;

pub(super) async fn html_show(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = params.first().map(|(_, v)| v.clone()).unwrap_or_default();
    serve_show(app, req, raw, Pick::First).await
}

/// `eportfolio_categories#show` (`/eportfolios/:id/:category_name`) and
/// `eportfolio_entries#show` (`/eportfolios/:id/:category_name/:entry_name`):
/// the same `eportfolios/show` page on the named category or page.
pub(super) async fn html_named(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let get = |i: usize| params.get(i).map(|(_, v)| v.clone());
    let raw = get(0).unwrap_or_default();
    let pick = match (get(1), get(2)) {
        (Some(c), Some(e)) => Pick::Entry(c, e),
        (Some(c), None) => Pick::Category(c),
        _ => Pick::First,
    };
    serve_show(app, req, raw, pick).await
}

pub(super) async fn html_category(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let mut parts = params.into_iter().map(|(_, value)| value);
    let raw = parts.next().unwrap_or_default();
    let pick = Pick::CategoryId(parts.next().unwrap_or_default());
    serve_show(app, req, raw, pick).await
}

/// `eportfolio_entries#show` (`/eportfolios/:eportfolio_id/entries/:id`):
/// the same `eportfolios/show` page on the entry selected by numeric id.
pub(super) async fn html_entry_show(
    State(app): State<AppState>,
    Path((eportfolio_id, entry_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_show(app, req, eportfolio_id, Pick::EntryId(entry_id)).await
}

/// Which category and page the show page opens on.
enum Pick {
    First,
    Category(String),
    CategoryId(String),
    Entry(String, String),
    EntryId(String),
}

/// What the view needs, read while `Env` borrows the request as a [`Call`].
struct View {
    ep: EportfolioRow,
    cat_id: i64,
    cat_name: String,
    cat_slug: Option<String>,
    page: store::EportfolioEntryRow,
    sections: Vec<Section>,
    /// `f.text_area :content`: the deserialized `content`'s `to_s`.
    textarea: String,
    structure: Vec<(store::EportfolioCategoryRow, Vec<store::EportfolioEntryRow>)>,
    entry_count: usize,
    owner_view: bool,
    env_owner_view: bool,
    /// `eportfolios#show` itself (not a named category or page).
    first_pick: bool,
    entry_pick: bool,
    category_pick: bool,
    manage: bool,
    update: bool,
    moderate: bool,
    show_deprecation: bool,
    logged_in: bool,
    templates: Templates,
    /// `@page.page_comments`: `(id, message, user name, created_at)`.
    comments: Vec<(i64, Option<String>, Option<String>, chrono::NaiveDateTime)>,
    now: chrono::NaiveDateTime,
    /// The session `params[:verifier]` rewrote, as a `Set-Cookie` value.
    session_cookie: Option<axum::http::HeaderValue>,
}

enum LoadOut {
    Unauthorized,
    View(View),
    Redirect(Response),
    EntryNotFound(i64),
}

async fn serve_show(app: AppState, req: Request, raw: String, pick: Pick) -> Response {
    let (parts, body) = req.into_parts();
    page::serve(app, Request::from_parts(parts.clone(), body), move |r| show_page(r, raw, pick, parts)).await
}

async fn show_page(req: Req, raw: String, pick: Pick, parts: axum::http::request::Parts) -> Result<Response, Fallback> {
    let headers = &parts.headers;
    let Req { mut ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    ctx.localized = true;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call, &raw, &pick).await;
    let Call { ctx, params, .. } = call;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    match view {
        Err(f) if f.0 == Fallback::NOT_FOUND.0 && !matches!(pick, Pick::First) => {
            super::not_found_after_rce(&req, headers, matches!(pick, Pick::Entry(..) | Pick::EntryId(_))).await
        }
        Ok(LoadOut::Unauthorized) => {
            super::unauthorized_after_rce(&req, headers, matches!(pick, Pick::Entry(..) | Pick::EntryId(_))).await
        }
        Ok(LoadOut::EntryNotFound(ep_id)) => {
            super::not_found_after_rce_ep(&req, headers, true, Some(ep_id)).await
        }
        Ok(LoadOut::Redirect(missing)) => Ok(missing),
        Ok(LoadOut::View(v)) => render(&req, v).await,
        Err(f) if f.0 == Fallback::RAISED.0 && !page::error_pages::is_xhr(headers) => {
            let Some(raised) = crate::after_write::page_raise(&parts) else { return Err(f) };
            if raised.class != "ActionView::Template::Error" {
                return Err(f);
            }
            if let Some(login) = &req.ctx.login {
                canvas_db::files_store::get_or_create_unfiled_folder(
                    req.ctx.app.db.default_pool(), "User", login.user.id, 0, req.ctx.clock.now_naive(),
                ).await?;
            }
            let message = r#"call add_body_class for ["full-width"] in the controller when using streaming templates"#;
            page::error_pages::streaming_failure(
                &req.ctx, parts, &format!("{message} caused by {message} caused by {}", raised.message),
            ).await
        }
        Err(f) => Err(f),
    }
}

/// `flash[:notice] = t(key, "Couldn't find that page")` and a redirect to
/// the eportfolio, with the session `params[:verifier]` may have changed.
async fn missing_page(call: &Call, mut sess: SessionHash, ep_id: i64, key: &str) -> Result<Response, Fallback> {
    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
    let msg = crate::i18n::t(&locale, key, "Couldn't find that page", &[]);
    sess.flash_keep_set("notice", &msg);
    let mut res = crate::routes::modules::redirect_302(&format!("{}/eportfolios/{ep_id}", call.origin), true)?;
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(&call.ctx.app.cookie_key, call.ctx.clock.now().timestamp()));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(res)
}

/// The view, or the missing page's redirect.
async fn load(call: &Call, raw: &str, pick: &Pick) -> Result<LoadOut, Fallback> {
    let mut e = Env::new(call, false, false).await?;
    let show_deprecation = e.deprecation_notice().await?;
    // only `eportfolios#show` skips `require_user`
    if !matches!(pick, Pick::First) && e.me().is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let id = e.local_id(raw)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let mut session = super::verify_session(&mut e, &ep);
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        if !matches!(pick, Pick::First) {
            return Ok(LoadOut::Unauthorized);
        }
        // `render_unauthorized_action` with no `@context`
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, login_no_store: true, ..Default::default() }));
    }
    let moderate = e.ep_grants(&facts, &ep, "moderate").await?;
    let manage = e.ep_grants(&facts, &ep, "manage").await?;
    let update = e.ep_grants(&facts, &ep, "update").await?;
    if matches!(pick, Pick::First) {
        e.ensure_defaults(&ep).await?;
    }
    let me = e.me();
    // ENV `owner_view`; only `eportfolios#show` also sets `@owner_view` for the template
    let env_owner_view = me == Some(ep.user_id) && call.params.get("view") != Some("preview");
    let owner_view = env_owner_view && matches!(pick, Pick::First);
    let templates = Templates::default();
    let cats = store::list_categories(e.pool, ep.id).await?;
    // `eportfolio_categories#show` on an empty category: an updater gets a
    // fresh "New Page" (`@portfolio.eportfolio_entries.create`)
    let category = match pick {
        Pick::Category(slug) => cats.iter().find(|c| c.slug.as_deref() == Some(slug.as_str())),
        Pick::CategoryId(raw) => {
            let id = crate::api::find::find_id(raw)?;
            cats.iter().find(|c| Some(c.id) == id)
        }
        _ => None,
    }.map(|cat| cat.id);
    if update
        && let Some(cat) = category
        && store::list_entries_for_category(e.pool, cat).await?.is_empty()
    {
        let flagged = ep.spam_status.is_none()
            && e.spam_match(&[ep.name.as_deref().unwrap_or_default(), "New Page"], None).await?;
        let now = e.now();
        let pos = store::next_entry_position(e.pool, cat).await?;
        // write-safety: Rails' rerun finds the new page
        store::create_entry(e.pool, ep.id, cat, pos, "New Page", Some(true), Some(true), "new-page", None, now)
            .await?;
        // write-safety: Rails' rerun finds the new page
        store::touch_eportfolio(e.pool, ep.id, now).await?;
        e.flag_spam(ep.id, flagged).await?;
    }
    let mut structure = Vec::with_capacity(cats.len());
    for c in cats {
        let entries = store::list_entries_for_category(e.pool, c.id).await?;
        structure.push((c, entries));
    }
    let by_slug = |slug: &str| {
        structure
            .iter()
            .find(|(c, _)| c.slug.as_deref() == Some(slug))
    };
    // `eportfolio_categories#show` rescues its `RecordNotFound`, and
    // `eportfolio_entries#show` checks for the page, with this redirect
    let cat_missing = "eportfolio_categories.errors.missing_page";
    let entry_missing = "eportfolio_entries.notices.missing_page";
    let (cat, page) = match pick {
        Pick::First => {
            let (cat, entries) = structure.first().ok_or(Fallback::nil_method("id"))?;
            (cat, entries.first().cloned().ok_or(Fallback::nil_method("content_sections"))?)
        }
        Pick::Category(_) | Pick::CategoryId(_) => {
            let Some((cat, entries)) = structure.iter().find(|(c, _)| Some(c.id) == category) else {
                return missing_page(call, session.unwrap_or_else(|| SessionHash::from_ctx(&call.ctx)), ep.id, cat_missing).await.map(LoadOut::Redirect);
            };
            let Some(page) = entries.first().cloned() else {
                return missing_page(call, session.unwrap_or_else(|| SessionHash::from_ctx(&call.ctx)), ep.id, cat_missing).await.map(LoadOut::Redirect);
            };
            (cat, page)
        }
        Pick::Entry(cslug, eslug) => {
            let Some((cat, entries)) = by_slug(cslug) else {
                return missing_page(call, session.unwrap_or_else(|| SessionHash::from_ctx(&call.ctx)), ep.id, entry_missing).await.map(LoadOut::Redirect);
            };
            let Some(one) = entries.iter().find(|e| e.slug.as_deref() == Some(eslug.as_str())) else {
                return missing_page(call, session.unwrap_or_else(|| SessionHash::from_ctx(&call.ctx)), ep.id, entry_missing).await.map(LoadOut::Redirect);
            };
            (cat, one.clone())
        }
        Pick::EntryId(raw_entry_id) => {
            let eid = e.local_id(raw_entry_id)?;
            let mut found = None;
            for (cat, entries) in &structure {
                if let Some(one) = entries.iter().find(|en| en.id == eid) {
                    found = Some((cat, one.clone()));
                    break;
                }
            }
            let Some((cat, one)) = found else {
                return Ok(LoadOut::EntryNotFound(ep.id));
            };
            (cat, one)
        }
    };
    let (mut sections, textarea) = parse_sections(page.content.as_deref())?;
    // an attachment section's `@portfolio.user.attachments.find(page_section["attachment_id"])`
    if sections.iter().any(|s| s.kind.as_deref() == Some("attachment")) {
        let files = store::user_attachments(e.pool, ep.user_id).await?;
        for section in sections.iter_mut().filter(|s| s.kind.as_deref() == Some("attachment")) {
            let raw = section.attachment.as_deref().unwrap_or_default();
            let aid = crate::api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
            let (_, uuid, _, name, ct, _) = files.iter().find(|f| f.0 == aid).ok_or(Fallback::NOT_FOUND)?;
            let ct = ct.as_deref().ok_or_else(|| Fallback::nil_method("match"))?;
            section.attachment_file = Some((
                uuid.clone().unwrap_or_default(),
                name.clone().unwrap_or_default(),
                ct.starts_with("image"),
            ));
        }
    }
    for section in &mut sections {
        if section.kind.as_deref() == Some("submission")
            && let Some(sid) = section.submission.as_deref().and_then(crate::api::find::where_id)
            && let Some(title) = store::owner_submission_assignment_title(e.pool, ep.user_id, sid).await?
        {
            section.preview = Some((sid, title.unwrap_or_default()));
        }
    }
    let comments = if owner_view { vec![] } else { store::entry_page_comments(e.pool, page.id).await? };
    let entry_count = store::list_entries_for_eportfolio(e.pool, ep.id).await?.len();
    // the page renders the loaded flash, which then goes
    let session_cookie = session.take().map(|mut sess| {
        sess.delete("flash");
        sess.to_set_cookie(&call.ctx.app.cookie_key, call.ctx.clock.now().timestamp())
    });
    Ok(LoadOut::View(View {
        cat_id: cat.id,
        cat_name: cat.name.clone().unwrap_or_default(),
        cat_slug: cat.slug.clone().filter(|s| !s.is_empty()),
        page,
        sections,
        textarea,
        structure,
        entry_count,
        owner_view,
        env_owner_view,
        first_pick: matches!(pick, Pick::First),
        entry_pick: matches!(pick, Pick::Entry(..) | Pick::EntryId(..)),
        category_pick: matches!(pick, Pick::CategoryId(..)),
        manage,
        update,
        moderate,
        show_deprecation,
        logged_in: me.is_some(),
        templates,
        comments,
        now: call.ctx.clock.now_naive(),
        session_cookie,
        ep,
    }))
}

/// The editing templates' file list, `file_uuid_*` divs and submission list.
#[derive(Default)]
struct Templates {
    /// `#edit_attachment_content .file_list`'s contents.
    file_list: String,
    /// The hidden `file_uuid_*` divs (`@files`).
    file_uuids: String,
    /// `<li class="submission">` items, or `None` for "No Submissions Found".
    submissions: Option<String>,
}

async fn editing_templates(
    pool: &canvas_db::PgPool,
    me: i64,
    now: &chrono::NaiveDateTime,
    ep_id: i64,
    l: &str,
    rtl: bool,
) -> Result<Templates, Fallback> {
    let left = if rtl { "right" } else { "left" };
    let right = if rtl { "left" } else { "right" };
    // `@current_user.attachments.to_a`
    let files = store::user_attachments(pool, me).await?;
    let mut t = Templates::default();
    for (id, uuid, ..) in &files {
        t.file_uuids += &format!("<div id=\"file_uuid_{id}\">{}</div>\n", h(uuid.as_deref().unwrap_or("")));
    }
    let active: Vec<_> = files.iter().filter(|f| f.2.as_deref() == Some("available")).collect();
    if active.is_empty() {
        let no_files = h(&crate::i18n::t(l, "eportfolios.show.no_files", "No Files Uploaded", &[]));
        t.file_list = format!("<b>{no_files}</b>");
    } else {
        let folders = store::user_active_folders(pool, me).await?;
        use canvas_policy::files_facts::{FilesScope, load_files};
        let scope = FilesScope { folders: folders.iter().map(|f| f.0).collect(), ..Default::default() };
        let facts = load_files(pool, &scope).await?;
        let locked: std::collections::HashSet<i64> = facts.files.folders.values()
            .filter(|folder| folder.currently_locked(*now))
            .map(|folder| folder.id)
            .collect();
        let roots: Vec<_> = folders.iter().filter(|f| f.2.is_none()).collect();
        fn tree(
            out: &mut String,
            items: &[(bool, i64, String, String)],
            folders: &[(i64, Option<String>, Option<i64>)],
            locked: &std::collections::HashSet<i64>,
            files: &[OwnerFile],
        ) {
            out.push_str("<ul>\n");
            for (is_file, id, name, mime) in items {
                let kind = if *is_file { "file" } else { "folder" };
                let lock_class = if !*is_file && locked.contains(id) { "folder_locked" } else { "" };
                out.push_str(&format!(
                    "<li class=\"{kind} {lock_class} {mime} {kind}_{id}\">\n<span class=\"id\" style=\"display: none;\">{id}</span>\n<span class=\"text name\">{}</span>\n",
                    h(name)
                ));
                if !*is_file {
                    let subs: Vec<_> = folders.iter().filter(|f| f.2 == Some(*id)).collect();
                    let fs: Vec<_> = files.iter().filter(|f| f.5 == Some(*id) && f.2.as_deref() != Some("deleted")).collect();
                    let mut children: Vec<(bool, i64, String, String)> =
                        subs.iter().map(|f| (false, f.0, f.1.clone().unwrap_or_default(), "folder".to_string())).collect();
                    children.extend(fs.iter().map(|f| {
                        (true, f.0, f.3.clone().unwrap_or_default(), canvas_serializers::attachment::mime_class(f.4.as_deref()).to_string())
                    }));
                    tree(out, &children, folders, locked, files);
                }
                out.push_str("</li>\n");
            }
            out.push_str("</ul>\n");
        }
        let items: Vec<(bool, i64, String, String)> =
            roots.iter().map(|f| (false, f.0, f.1.clone().unwrap_or_default(), "folder".to_string())).collect();
        t.file_list = "<b></b>\n".into();
        tree(&mut t.file_list, &items, &folders, &locked, &files);
    }
    let subs = store::user_recent_submissions(pool, me).await?;
    if !subs.is_empty() {
        let click_to_select = h(&crate::i18n::t_inferred(l, "click to select", &[]));
        let mut out = String::new();
        for (sid, title, course, submitted, updated, ids, _) in &subs {
            let count = super::attachment_count(pool, *sid, ids.as_deref()).await?;
            let attachments = if count > 0 {
                h(&crate::i18n::t_count(l, "eportfolios.show.attachment_count", "1 Attachment", "%{count} Attachments", count, &[]))
            } else {
                String::new()
            };
            let label = format!("{}, {}", h(title.as_deref().unwrap_or("")), h(course.as_deref().unwrap_or("")));
            out += &format!(
                "<li class=\"submission \" id=\"submission_{sid}\">
  <a href=\"/eportfolios/{ep_id}/entries/{{PAGE}}/submissions/{sid}\" style=\"display: none;\" class=\"submission_info\"> {label} </a>
  <span role=\"button\" class=\"Button Button--link\" style=\"font-size: 1.2em;\" tabindex=\"0\"> {label} <span class=\"screenreader-only\"> {click_to_select} </span> </span>
  <div style=\"float: {right}; font-size: 0.8em; color: #aaa; margin-{right}: 20px; margin-top: 0.5em;\">{}</div>
  <div style=\"font-size: 0.8em; color #aaa; margin-{left}: 20px;\"> {attachments}</div>
  <div class=\"clear\"></div>
</li>\n",
                crate::i18n::datetime_string_event(l, submitted.unwrap_or(*updated), *now),
            );
        }
        t.submissions = Some(out);
    }
    Ok(t)
}

async fn render(req: &Req, mut v: View) -> Result<Response, Fallback> {
    let session_cookie = v.session_cookie.take();
    let shell = if req.ctx.login.is_some() { Shell::load(req).await? } else { Shell::load_anonymous(req).await? };
    shell.utc_only()?;
    let l = shell.locale.as_str();
    let rtl = crate::i18n::rtl(l);
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    if v.manage && !v.owner_view {
        v.templates = editing_templates(pool, shell.user.id, &now, v.ep.id, l, rtl).await?;
    }
    let assets = page::assets::get().map_err(Fallback)?;
    let img = |p: &str| assets.path_to_asset(p);
    let (move_png, delete_png, loader_gif) =
        (img("images/move.png"), img("images/delete.png"), img("images/ajax-loader-bar.gif"));
    let ep = &v.ep;
    let ep_name = ep.name.clone().unwrap_or_default();
    let page_name = v.page.name.clone().unwrap_or_default();
    let origin = format!("{}://{}", req.scheme, req.host);

    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: req.ctx.login.is_some(),
            context: RceContext::None,
            account_chain: None,
        },
    )
    .await?;
    env.insert("eportfolio_id".into(), json!(ep.id.to_string()));
    env.insert("category_id".into(), json!(v.cat_id.to_string()));
    env.insert("owner_view".into(), json!(v.env_owner_view));
    if v.first_pick {
        env.insert("show_eportfolio_deprecation_notice".into(), json!(v.show_deprecation));
    }
    if req.ctx.login.is_some() {
        let me = shell.user.id;
        let unfiled = canvas_db::files_store::get_or_create_unfiled_folder(pool, "User", me, 0, now).await?;
        env.insert("folder_id".into(), json!(unfiled.id.to_string()));
        env.insert("context_code".into(), json!(format!("user_{me}")));
    }
    env.insert("SKIP_ENHANCING_USER_CONTENT".into(), json!(true));
    env.insert("SECTION_COUNT_IDX".into(), json!(v.sections.len()));

    let mut crumbs = vec![Crumb::link(ep_name.clone(), format!("/eportfolios/{}", ep.id))];
    if v.owner_view {
        crumbs.push(Crumb::text(crate::i18n::t(l, "crumbs.eportfolio_welcome", "Welcome to Your ePortfolio", &[])));
    } else if let Some(cs) = &v.cat_slug {
        crumbs.push(Crumb::link(v.cat_name.clone(), format!("/eportfolios/{}/{cs}", ep.id)));
        if let Some(ps) = v.page.slug.as_deref().filter(|s| !s.is_empty()) {
            crumbs.push(Crumb::link(page_name.clone(), format!("/eportfolios/{}/{cs}/{ps}", ep.id)));
        }
    }
    let uuid = ep.uuid.clone().unwrap_or_default();
    let feed_title = h(&crate::i18n::t(l, "eportfolios.titles.feed", "Eportfolio Atom Feed", &[]));
    let head_extra = if v.entry_pick || v.category_pick {
        String::new()
    } else if v.update {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"{feed_title}\" href=\"/feeds/eportfolios/{}.atom?verifier={}\" />",
            ep.id,
            h(&uuid)
        )
    } else if ep.public == Some(true) {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"{feed_title}\" href=\"/feeds/eportfolios/{}.atom\" />",
            ep.id
        )
    } else {
        String::new()
    };

    // `form_tag` adds the token only while forgery protection is on
    let csrf = if req.ctx.csrf.protect {
        let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
        let _ = getrandom::fill(&mut pad);
        let token = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
        format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", h(&token))
    } else {
        String::new()
    };
    let content = if v.owner_view {
        owner_content(&v, &origin, &uuid, &csrf, l, rtl)
    } else {
        let quota = canvas_db::files_store::get_quota(pool, "User", shell.user.id, Some(shell.site_admin)).await?.0;
        page_content(&v, &origin, &move_png, &loader_gif, quota, &csrf, l, rtl)
    };
    let dep_div = if v.show_deprecation {
        "<div id=\"eportfolio_deprecation_notice_mount\"></div>\n"
    } else {
        ""
    };
    let content = format!("<div id=\"eportfolio_portal_mount\"></div>\n{dep_div}{content}{}", footer(&v, l));

    let page = Page {
        // `use_new_math_equation_handling?` is false in `eportfolio_entries`
        legacy_math: v.entry_pick,
        title: Some(crate::i18n::join_title(l, &[&page_name, &v.cat_name, &ep_name])),
        js_bundles: vec!["eportfolio", "eportfolios_wizard_box"],
        deferred_js_bundles: vec!["eportfolios_wizard_box"],
        css_bundles: vec!["tinymce", "instructure_eportfolio"],
        env,
        crumbs,
        content,
        left_side: Some("<div id='section_list_mount'></div>".into()),
        right_side: Some(right_side(&v, &csrf, l)),
        wizard_box: Some(wizard_box(v.owner_view, ep.id, &delete_png, l)),
        head_extra,
        ..Page::default()
    };
    let mut res = page::render(req, &shell, page).await?;
    if let Some(cookie) = session_cookie {
        res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
        res.extensions_mut().insert(page::FlashSwept);
    }
    Ok(res)
}

fn edit_link_text(l: &str) -> String {
    let raw = crate::i18n::t(l, "eportfolios.edit_link_text", "%{edit_icon} Edit This Page", &[("edit_icon", "\x01")]);
    h(&raw).replace('\x01', "<i class=\"icon-edit\"></i>")
}

fn help_link_text(l: &str) -> String {
    let raw = crate::i18n::t(l, "eportfolios.help_link_text", "%{help_icon} How Do I...?", &[("help_icon", "\x01")]);
    h(&raw).replace('\x01', "<i class=\"icon-question\"></i>")
}

fn right_side(v: &View, csrf: &str, l: &str) -> String {
    let editing = v.manage && !v.owner_view;
    let mut s = String::from("<div id=\"page_sidebar\">\n");
    if editing {
        let help = help_link_text(l);
        s += &format!("<div class=\"rs-margin-bottom\">\n<a href=\"#\" class=\"wizard_popup_link\">{help}</a>\n</div>\n");
    }
    s += "<div id=\"section_pages\">\n";
    if v.moderate {
        let id = v.ep.id;
        let is_possible = v.ep.spam_status.as_deref() == Some("flagged_as_possible_spam");
        let is_spam = matches!(v.ep.spam_status.as_deref(), Some("marked_as_spam" | "flagged_as_possible_spam"));
        if is_spam {
            let lbl = h(&crate::i18n::t_inferred(l, "Mark as Safe", &[]));
            s += &format!(
                "<form class=\"ic-Form-group\" id=\"mark_eportfolio_safe_form\" action=\"/eportfolios/{id}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"eportfolio[spam_status]\" value=\"marked_as_safe\"/><button type=\"submit\" class=\"Button Button--default button-sidebar-wide\"><i class=\"icon-check\"></i>&nbsp;{lbl}</button></form>"
            );
            if is_possible {
                let lbl = h(&crate::i18n::t_inferred(l, "Confirm as Spam", &[]));
                s += &format!(
                    "<form class=\"edit_eportfolio\" id=\"mark_eportfolio_spam_form\" action=\"/eportfolios/{id}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"eportfolio[spam_status]\" value=\"marked_as_spam\"/><button type=\"submit\" class=\"Button Button--default button-sidebar-wide\"><i class=\"icon-flag\"></i>&nbsp;{lbl}</button></form>"
                );
            }
        } else {
            let lbl = h(&crate::i18n::t_inferred(l, "Mark as Spam", &[]));
            s += &format!(
                "<form class=\"edit_eportfolio\" id=\"edit_eportfolio_spam_form\" action=\"/eportfolios/{id}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"eportfolio[spam_status]\" value=\"marked_as_spam\"/><button type=\"submit\" class=\"Button button-sidebar-wide\"><i class=\"icon-flag\"></i>&nbsp;{lbl}</button></form>"
            );
        }
    }
    s += "<div id='page_list_mount'></div>\n</div>\n";
    if editing {
        let edit = edit_link_text(l);
        let back = h(&crate::i18n::t(l, "eportfolios.show.links.back", "Back to Portfolio Dashboard", &[]));
        let add_content = h(&crate::i18n::t(l, "eportfolios.show.headers.add_content", "Add Content", &[]));
        let rich = h(&crate::i18n::t(l, "eportfolios.show.links.rich_content", "Rich Text Content", &[]));
        let html_c = h(&crate::i18n::t(l, "eportfolios.show.links.html_content", "HTML/Embedded Content", &[]));
        let sub = h(&crate::i18n::t(l, "eportfolios.show.links.choose_submission", "Course Submission", &[]));
        let file = h(&crate::i18n::t(l, "eportfolios.show.links.file_uload", "Image/File Upload", &[]));
        s += &format!(
            "<div class=\"edit_content_link_holder\">
  <a href=\"#\" class=\"edit_content_link btn button-sidebar-wide\">{edit}</a>
  <a href=\"/eportfolios/{}\" class=\"icon-arrow-left\">{back}</a>
</div>
<div id=\"edit_page_sidebar\">
  <h2 class=\"header\">{add_content}</h2>
  <div>
    <ul>
      <li><a class=\"add_content_link add_rich_content_link\" href=\"#\">{rich}</a></li>
      <li><a class=\"add_content_link add_html_link\" href=\"#\">{html_c}</a></li>
      <li><a class=\"add_content_link add_submission_link\" href=\"#\">{sub}</a></li>
      <li><a class=\"add_content_link add_file_link\" href=\"#\">{file}</a></li>
    </ul>
    <div id=\"side_button_mount\"></div>
  </div>
</div>\n",
            v.ep.id
        );
    }
    s + "</div>"
}

fn owner_content(v: &View, origin: &str, uuid: &str, csrf: &str, l: &str, rtl: bool) -> String {
    let left = if rtl { "right" } else { "left" };
    let id = v.ep.id;
    let h_welcome = h(&crate::i18n::t(l, "eportfolios.show.headers.welcome", "Welcome to Your ePortfolio", &[]));
    let p_welcome = h(&crate::i18n::t(
        l,
        "eportfolios.show.welcome",
        "If this is your first time here, you may want to pop up the wizard and see\nhow best to get started. Otherwise you can quickly add recent submissions\nor just jump straight to the portfolio.",
        &[],
    ));
    let l_wizard = h(&crate::i18n::t(l, "eportfolios.show.links.wizard", "Getting Started Wizard", &[]));
    let l_port = h(&crate::i18n::t(l, "eportfolios.show.links.portfolio", "Go to the Actual ePortfolio", &[]));
    let mut s = String::new();
    match v.ep.spam_status.as_deref() {
        Some("flagged_as_possible_spam") => {
            let msg = h(&crate::i18n::t_inferred(
                l,
                "This ePortfolio has been flagged as possible spam. Until it has been reviewed by an administrator, it will only be visible to you. Please contact an administrator if you have any questions.",
                &[],
            ));
            s += &format!(
                "<p>\n  <div class=\"ic-flash-warning eportfolio_spam_message\">\n    <div class=\"ic-flash__icon\" aria-hidden=\"true\">\n      <i class=\"icon-warning\"></i>\n    </div>\n    {msg}\n  </div>\n</p>\n"
            );
        }
        Some("marked_as_spam") => {
            let msg = h(&crate::i18n::t_inferred(
                l,
                "This ePortfolio has been identified as spam, and is only visible to you. Please contact an administrator if you have any questions.",
                &[],
            ));
            s += &format!(
                "<p>\n  <div class=\"ic-flash-error eportfolio_spam_message\">\n    <div class=\"ic-flash__icon\" aria-hidden=\"true\">\n      <i class=\"icon-warning\"></i>\n    </div>\n    {msg}\n  </div>\n</p>\n"
            );
        }
        _ => {}
    }
    s += &format!(
        "<h2>{h_welcome}</h2>
<p>{p_welcome}</p>
<ul class=\"unstyled_list\" style=\"padding-{left}: 20px; margin-bottom: 20px; line-height: 1.8em; font-size: 1.2em;\">
  <li><a href=\"?view=wizard_box\" class=\"wizard_popup_link icon-question\">{l_wizard}</a></li>
  <li><a href=\"?view=preview\" class=\"icon-arrow-right\">{l_port}</a></li>
</ul>\n"
    );
    if v.ep.public == Some(true) {
        let h_pub = h(&crate::i18n::t(l, "eportfolios.show.headers.public_eportfolio", "Your ePortfolio is Public", &[]));
        let p_pub_raw = crate::i18n::t(
            l,
            "eportfolios.show.public_eportfolio",
            "      That means anyone who knows the address of your portfolio can view it.\n      You can make your portfolio private by *changing your portfolio\n      settings*.\n",
            &[],
        );
        let p_pub = crate::i18n::wrap_html_first(&p_pub_raw, "<a href=\"#\" class=\"portfolio_settings_link\"><b>", "</b></a>");
        s += &format!("<h3>{h_pub}</h3>\n<p>{p_pub}</p>\n");
    } else {
        let u = h(uuid);
        let h_priv = h(&crate::i18n::t(l, "eportfolios.show.headers.private_eportfolio", "Your ePortfolio is Private", &[]));
        let p_priv = h(&crate::i18n::t(
            l,
            "eportfolios.show.private_eportfolio",
            "      That means people can't find it or even view it without permission. You\n      can see it since it's your portfolio, but if you want to let anybody else\n      see it, you'll need to copy and share the following special link so\n      they can access your portfolio:\n",
            &[],
        ));
        let l_share = h(&crate::i18n::t(
            l,
            "eportfolios.show.links.share",
            "Copy and share this link to give others access to your private ePortfolio:",
            &[],
        ));
        s += &format!(
            "<h3>{h_priv}</h3>
<p>{p_priv}</p>
<p>
{l_share}<br />
  <a href=\"/eportfolios/{id}?verifier={u}\" id=\"eportfolio_share_link\" style=\"overflow-wrap: break-word;\">
    {origin}/eportfolios/{id}?verifier={u}
  </a>
</p>\n"
        );
    }
    let h_recent = h(&crate::i18n::t(l, "eportfolios.show.headers.recent_submissions", "Recent Submissions", &[]));
    s += &format!("<h3>{h_recent}</h3>\n<div id=\"recent_submission_mount\"></div>\n<ul id=\"eportfolio_structure\" style=\"display: none;\">\n");
    for (c, entries) in &v.structure {
        s += &format!("<li id=\"structure_category_{}\" class=\"category\">\n<ul class=\"entry_list\">\n", c.id);
        for e in entries {
            s += &format!(
                "<li id=\"structure_entry_{}\" class=\"entry\"><span class=\"name\">{}</span></li>\n",
                e.id,
                h(e.name.as_deref().unwrap_or(""))
            );
        }
        s += &format!("</ul>\n<span class=\"name\">{}</span>\n</li>\n", h(c.name.as_deref().unwrap_or("")));
    }
    s += "<li id=\"structure_category_blank\" class=\"category\"><ul class=\"entry_list\"></ul><span class=\"name\">&nbsp;</span></li>
<li id=\"structure_entry_blank\" class=\"entry\"><span class=\"name\">&nbsp;</span></li>
</ul>\n";
    let pages = h(&crate::i18n::t_count(
        l,
        "eportfolios.show.delete_confirm",
        "You currently have 1 page in this ePortfolio. Are you sure you want to delete the entire ePortfolio?",
        "You currently have %{count} pages in this ePortfolio. Are you sure you want to delete the entire ePortfolio?",
        v.entry_count as i64,
        &[],
    ));
    let l_dl = h(&crate::i18n::t(l, "eportfolios.show.links.download_eportfolio", "Download the contents of this ePortfolio as a zip file", &[]));
    let collecting = h(&crate::i18n::t_inferred(
        l,
        "Collecting ePortfolio resources. This may take a while if you have a lot of files in your ePortfolio.",
        &[],
    ));
    let l_del = h(&crate::i18n::t(l, "eportfolios.show.links.delete", "Delete this ePortfolio", &[]));
    let b_del = h(&crate::i18n::t(l, "eportfolios.show.buttons.delete", "Delete ePortfolio", &[]));
    let b_cancel = h(&crate::i18n::t(l, "buttons.cancel", "Cancel", &[]));
    s += &format!(
        "<div style=\"text-align: {left}; font-size: 1.2em; margin: 30px 10px 0;\">
  <a href=\"/eportfolios/{id}/export\" class=\"download_eportfolio_link icon-zipped\">{l_dl}</a>
  <div style=\"display: none; font-size: 1.2em;\" id=\"downloading_eportfolio_message\">
    <span class=\"message\">{collecting}</span>
    <div style=\"margin: 20px 10px;\"><div id=\"export_progress\"></div></div>
  </div>
</div>
<div style=\"text-align: {left}; font-size: 1.2em; margin: 30px 10px 0;\">
  <a href=\"{origin}/eportfolios/{id}\" class=\"delete_eportfolio_link icon-trash\">{l_del}</a>
</div>
<form id=\"delete_eportfolio_form\" style=\"margin-top: 20px; margin-{left}: 20px; display: none;\" action=\"{origin}/eportfolios/{id}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />{csrf}
  {pages}
  <div class=\"button-container\">
    <button type=\"submit\" class=\"btn\">{b_del}</button>
    <button type=\"button\" class=\"btn button-secondary delete_eportfolio_link\">{b_cancel}</button>
  </div>
</form>"
    );
    s
}

fn section_html(idx: &str, section: Option<&Section>, move_png: &str, ep_id: i64, page_id: i64, l: &str, rtl: bool) -> String {
    let left = if rtl { "right" } else { "left" };
    let right = if rtl { "left" } else { "right" };
    let default_body = h(&crate::i18n::t(l, "eportfolios.page_section.rich_text.default_content", "Nothing Entered Yet", &[]));
    let section = section.filter(|s| !s.blank);
    let (type_name, body) = match section {
        None => (
            h(&crate::i18n::t(l, "eportfolios.page_section.section_types.rich_text", "Rich Text Content", &[])),
            String::new(),
        ),
        Some(r) => {
            let tn = match r.kind.as_deref().unwrap_or_default() {
                "" => String::new(),
                "rich_text" => h(&crate::i18n::t(l, "eportfolios.page_section.section_types.rich_text", "Rich Text Content", &[])),
                "html" => h(&crate::i18n::t(l, "eportfolios.page_section.section_types.html", "HTML/Embedded Content", &[])),
                "submission" => h(&crate::i18n::t(l, "eportfolios.page_section.section_types.submission", "Course Submission", &[])),
                "attachment" => h(&crate::i18n::t(l, "eportfolios.page_section.section_types.attachment", "Image/File Upload", &[])),
                _ => String::new(),
            };
            let b = if let Some((uuid, name, image)) = &r.attachment_file {
                let href = format!("/eportfolios/{ep_id}/entries/{page_id}/files/{}", h(uuid));
                let inner = if *image {
                    format!("<a href=\"{href}\" class=\"no-hover\"><img alt=\"{}\" src=\"{href}\" /></a>", h(name))
                } else {
                    let text = crate::i18n::t_wrapped(
                        l,
                        "eportfolios.page_section.links.download_attachment",
                        "Click here to Download *%{attachment}*",
                        &[("attachment", name)],
                        &["<span class=\"filename\">\\1</span>"],
                    );
                    format!("<a href=\"{href}\">\n              {text}\n            </a>")
                };
                format!("\n        <div style=\"text-align: center;\" class=\"attachment\">\n          \n            {inner}\n          \n        </div>\n      ")
            } else if let Some((sid, asg_title)) = &r.preview {
                let title = h(&crate::i18n::t_inferred(l, "%{assignment} preview", &[("assignment", asg_title)]));
                format!(
                    "<iframe class=\"submission_preview\" src=\"/eportfolios/{ep_id}/entries/{page_id}/submissions/{sid}\" style=\"border: 1px solid #aaa; width: 100%; height: 300px; display: block; margin-{left}: auto; margin-{right}: auto;\" title=\"{title}\">\n          </iframe>"
                )
            } else {
                r.body.clone().unwrap_or(default_body)
            };
            (tn, b)
        }
    };
    let stype = h(section.and_then(|s| s.kind.as_deref()).unwrap_or("rich_text"));
    let attachment = section.and_then(|s| s.attachment.as_deref());
    let submission = section.and_then(|s| s.submission.as_deref());
    let read_only = if submission.is_some() || attachment.is_some() { "read_only" } else { "" };
    let attachment_id = attachment.map(h).unwrap_or_else(|| "&nbsp;".into());
    let submission_id = submission.map(h).unwrap_or_else(|| "&nbsp;".into());
    let move_title = h(&crate::i18n::t(l, "eportfolios.page_section.titles.move_section", "Drag to rearrange sections", &[]));
    let move_alt = h(&crate::i18n::t_inferred(l, "Drag to rearrange sections", &[]));
    let del_title = h(&crate::i18n::t(l, "eportfolios.page_section.titles.delete_section", "Delete this section", &[]));
    format!(
        "<div class=\"section {read_only}\" id=\"page_section_{idx}\">
  <a href=\"#\" class=\"move_link no-hover\" title=\"{move_title}\"><img alt=\"{move_alt}\" src=\"{move_png}\" /></a>
  <div class=\"section_type_name\"> {type_name} </div>
  <div class=\"links\">
    <a href=\"#\" class=\"delete_page_section_link no-hover\" title=\"{del_title}\"><i class=\"icon-trash standalone-icon\"></i></a>
  </div>
  <div class=\"section_content\"> {body} </div>
  <div style=\"display: none;\">
    <span class=\"section_type\">{stype}</span>
    <span class=\"attachment_id\">{attachment_id}</span>
    <span class=\"submission_id\">{submission_id}</span>
  </div>
</div>\n"
    )
}

#[allow(clippy::too_many_arguments)]
fn page_content(v: &View, origin: &str, move_png: &str, loader_gif: &str, quota: i64, csrf: &str, l: &str, rtl: bool) -> String {
    let left = if rtl { "right" } else { "left" };
    let right = if rtl { "left" } else { "right" };
    let (id, pid) = (v.ep.id, v.page.id);
    let mut s = String::new();
    if v.manage {
        let edit = edit_link_text(l);
        s += &format!(
            "<div style=\"float: {right}; display: none;\"><a href=\"#\" class=\"edit_content_link icon-edit\">{edit}</a></div>\n"
        );
    }
    let name = h(v.page.name.as_deref().unwrap_or(""));
    s += &format!(
        "<h2 id=\"eportfolio_entry_{pid}\"><span class=\"name\">{name}</span></h2>
<form class=\"edit_eportfolio_entry\" id=\"edit_page_form\" action=\"{origin}/eportfolios/{id}/entries/{pid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />{csrf}
<div id=\"page_name_mount\"></div>
<div class=\"form_content\">
  <input id=\"page_name_field\" autocomplete=\"off\" type=\"hidden\" value=\"{name}\" name=\"eportfolio_entry[name]\" />
</div>
<div id=\"page_content\">\n"
    );
    for (i, sec) in v.sections.iter().enumerate() {
        s += &section_html(&i.to_string(), Some(sec), move_png, id, pid, l, rtl);
    }
    let allow = v.page.allow_comments == Some(true);
    let show = v.page.show_comments == Some(true);
    let checked = |b: bool| if b { " checked=\"checked\"" } else { "" };
    let textarea = h(&v.textarea);
    let lbl_allow = h(&crate::i18n::t(l, "eportfolios.show.labels.allow_comments", "Allow Comments on this Page", &[]));
    let lbl_show = h(&crate::i18n::t(l, "eportfolios.show.labels.show_comments", "Make Comments Public", &[]));
    let sw_html = crate::i18n::t(l, "editor.switch_editor_html", "HTML Editor", &[]);
    let sw_rce = h(&crate::i18n::t(l, "editor.switch_editor_rich_text", "Rich Content Editor", &[]));
    s += &format!(
        "</div>
<div class=\"form_content\">
  <input name=\"eportfolio_entry[allow_comments]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"allow_comments\" type=\"checkbox\" value=\"1\"{} name=\"eportfolio_entry[allow_comments]\" id=\"eportfolio_entry_allow_comments\" />
  <label for=\"eportfolio_entry_allow_comments\">{lbl_allow}</label>
  <div style=\"margin-{left}: 40px;\" class=\"show_comments_box {}\">
    <input name=\"eportfolio_entry[show_comments]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"show_comments\" type=\"checkbox\" value=\"1\"{} name=\"eportfolio_entry[show_comments]\" id=\"eportfolio_entry_show_comments\" />
    <label for=\"eportfolio_entry_show_comments\">{lbl_show}</label>
  </div>
</div>
<div id=\"page_button_mount\"></div>
<table class=\"formtable\" style=\"width: 100%; display: none;\">
  <tr>
    <td colspan=\"2\">
      <div style=\"text-align: {right}; margin-{right}: 5%; font-size: 0.8em;\">
        <a href=\"#\" class=\"switch_views_link\">{sw_html}</a>
        <a href=\"#\" class=\"switch_views_link\" style=\"display:none;\">{sw_rce}</a>
      </div>
      <textarea id=\"edit_page_content\" style=\"width: 98%; height: 300px;\" name=\"eportfolio_entry[content]\">\n{textarea}</textarea>
    </td>
  </tr><tr>
  </tr>
</table>
</form>\n",
        checked(allow),
        if allow { "" } else { "disabled" },
        checked(show),
    );
    s += &section_html("blank", None, move_png, id, pid, l, rtl);
    if v.manage {
        let quota_str = crate::i18n::number_to_human_size(l, quota);
        let bl_html = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.html_content", "Copy and paste your HTML code into the box below", &[])));
        let bl_sub = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.choose_submission", "Select an assignment submission to embed in this page", &[])));
        let b_cancel = h(&crate::i18n::t(l, "buttons.cancel", "Cancel", &[]));
        let b_sel_sub = h(&crate::i18n::t(l, "eportfolios.show.buttons.select_submission", "Select Submission", &[]));
        let bl_file = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.file_select", "Select a file to include on this page", &[])));
        let bl_upload = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.file_upload", "Or upload a new file", &[])));
        let quota_msg = h(&crate::i18n::t_inferred(l, "%{file_size_limit} user file quota applies", &[("file_size_limit", &quota_str)]));
        let b_up_file = h(&crate::i18n::t(l, "eportfolios.show.buttons.upload_file", "Select/Upload File", &[]));
        let bl_load_sub = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.loading_submission", "Loading Submission", &[])));
        let bl_up = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.uploading_file", "Uploading", &[])));
        let preview_title = h(&crate::i18n::t_inferred(l, "Preview", &[]));
        let no_subs = h(&crate::i18n::t(l, "eportfolios.show.no_submissions", "No Submissions Found", &[]));
        s += &format!(
            "<div id=\"edit_content_templates\" style=\"display: none;\">
  <div class=\"edit_rich_text_content form_content\" style=\"display: none;\">
    <textarea class=\"edit_section\" id=\"edit_section_blank\" style=\"width: 95%; margin-{left}: auto; margin-{right}: auto; height: 200px;\"></textarea>
  </div>
  <div class=\"edit_html_content form_content\" style=\"display: none;\">
    {bl_html}<br/>
    <textarea class=\"edit_section\" id=\"edit_html_section_blank\" style=\"width: 95%; margin-{left}: auto; margin-{right}: auto; height: 150px;\"></textarea>
  </div>
  <div class=\"edit_submission_content form_content\" style=\"display: none;\">
    {bl_sub}<br/>
{submissions}
    <div class='button-container button-container-right-aligned clearfix'>
      <button type=\"button\" class=\"cancel_content_button btn button-secondary btn-small\"> {b_cancel} </button>
      <button type=\"button\" class=\"select_submission_button btn btn-primary btn-small\"> {b_sel_sub} </button>
    </div>
  </div>
  <div class=\"edit_attachment_content form_content\" style=\"display: none;\">
    <div style=\"width: 400px; margin: 0 auto; text-align: {left};\">
      {bl_file}<br/>
      <div class=\"file_list\" style=\"margin-{left}: 50px; max-height: 200px; overflow: auto;\">
        {file_list}
      </div><br/>
      {bl_upload}<br/>
      <input class=\"file_upload\" style=\"padding-{left}: 50px;\" type=\"file\" name=\"attachment[uploaded_data]\" id=\"attachment_uploaded_data\" />
      <div style=\"font-size: 0.8em; margin-{left}: 20px;\"> {quota_msg} </div>
    </div>
    <div class='button-container button-container-right-aligned'>
      <button type=\"button\" class=\"upload_file_button btn btn-small\">{b_up_file}</button>
      <button type=\"button\" class=\"cancel_content_button btn btn-small\">{b_cancel}</button>
    </div>
  </div>
  <div class=\"loading_submission\" style=\"text-align: center;\">
    <img alt=\"\" src=\"{loader_gif}\" /><br/>
    {bl_load_sub}<span class=\"submission_name\">&nbsp;</span>...
  </div>
  <div class=\"uploading_file\" style=\"text-align: center;\">
    <img alt=\"\" src=\"{loader_gif}\" /><br/>
    {bl_up}<span class=\"file_name\">&nbsp;</span>...
  </div>
  <form id=\"upload_file_form\" action=\"#\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}
</form>  <iframe class=\"submission_preview\" style=\"border: 1px solid #aaa; width: 95%; height: 300px; display: block; margin-{left}: auto; margin-{right}: auto;\" src=\"about:blank\" title=\"{preview_title}\">
  </iframe>
</div>
<div style=\"display: none;\">
{file_uuids}</div>\n",
            file_list = v.templates.file_list,
            file_uuids = v.templates.file_uuids,
            submissions = match &v.templates.submissions {
                None => format!("<div style=\"margin: 5px 20px;\">{no_subs}</div>\n<ul class=\"submission_list\">\n</ul>"),
                Some(items) => format!("<ul class=\"submission_list\">\n{}</ul>", items.replace("{PAGE}", &pid.to_string())),
            },
        );
    }
    // `#page_comments_holder`
    let heading_style = if show || allow || v.update { "" } else { "display: none;" };
    let h_comments = h(&crate::i18n::t(l, "eportfolios.show.headings.page_comments", "Page Comments", &[]));
    s += &format!(
        "<div id=\"page_comments_holder\" style=\"margin-top: 50px;\">\n<h2 style=\"{heading_style}\">{h_comments}</h2>\n"
    );
    let anon_lbl = crate::i18n::t(l, "anonymous", "Anonymous", &[]);
    let comment_html = |c: Option<&(i64, Option<String>, Option<String>, chrono::NaiveDateTime)>| {
        let delete = if v.update {
            let target = c.map_or("%7B%7B%20id%20%7D%7D".to_string(), |c| c.0.to_string());
            format!("<a href=\"/eportfolios/{id}/entries/{pid}/comments/{target}\" class=\"delete_comment_link no-hover\"><i class=\"icon-trash standalone-icon\"></i></a>")
        } else {
            String::new()
        };
        let (cid, style, name, at, msg) = match c {
            Some((cid, msg, name, at)) => (
                cid.to_string(),
                "",
                h(name.as_deref().unwrap_or(&anon_lbl)),
                crate::i18n::datetime_string_event(l, *at, v.now),
                h(msg.as_deref().unwrap_or("")),
            ),
            None => ("{{ blank }}".to_string(), "display: none;", "&nbsp;".into(), "&nbsp;".into(), "&nbsp;".into()),
        };
        format!(
            "<div class=\"comment\" id=\"comment_{cid}\" style=\"{style} border: 0px solid #aaa; margin-bottom: 10px;\">
  <div class=\"user_name pull-left\">{name}</div>
  <div style=\"float: {right};\">
    <span class=\"created_at\" style=\"color: #888; font-size: 0.8em;\">{at}</span>
    {delete}
  </div>
  <div class=\"clear\" style=\"border-top: 1px solid #ccc;\"></div>
  <div class=\"message message-eportfolios\">{msg}</div>
</div>\n"
        )
    };
    if show || v.update {
        if !v.comments.is_empty() && !show {
            let priv_c_raw = crate::i18n::t(
                l,
                "eportfolios.show.private_comments",
                "        Right now only you can see the comments for this page. You can make the\n        comments public if you like by *changing the settings for this page*.\n",
                &[],
            );
            let priv_c = crate::i18n::wrap_html_first(&priv_c_raw, "<a href=\"#\" class=\"edit_content_link\"><b>", "</b></a>");
            s += &format!("<p>{priv_c}</p>\n");
        }
        s += "<div id=\"page_comments\" style=\"padding: 5px 20px;\">\n";
        if v.comments.is_empty() {
            let no_c = h(&crate::i18n::t(l, "eportfolios.show.no_comments", "No Comments", &[]));
            s += &format!("{no_c}\n");
        }
        for c in &v.comments {
            s += &comment_html(Some(c));
        }
        s += "</div>\n";
        s += &comment_html(None);
    } else if allow {
        let wo_c = h(&crate::i18n::t(
            l,
            "eportfolios.show.write_only_comments",
            "      Comments for this page are private. You can make comments, but only the\n      portfolio's owner will be able to see them.\n",
            &[],
        ));
        s += &format!("<p>{wo_c}</p>\n");
    }
    if allow {
        let bl_add_c = h(&crate::i18n::before_label(l, &crate::i18n::t(l, "eportfolios.show.labels.add_comment", "Add a New Comment", &[])));
        let inner = if v.logged_in {
            let b_add_c = h(&crate::i18n::t(l, "eportfolios.show.buttons.add_comment", "Add Comment", &[]));
            format!(
                "<textarea style=\"width: 400px; height: 75px;\" name=\"page_comment[message]\" id=\"page_comment_message\">\n</textarea>
<div class=\"button-container\">
  <button type=\"submit\" class=\"btn btn-primary\"><i class=\"icon-discussion\"></i> {b_add_c}</button>
</div>"
            )
        } else {
            let raw = crate::i18n::t(
                l,
                "eportfolios.show.login_required",
                "You must be *logged in* to make comments on this page.",
                &[],
            );
            let wrapped = crate::i18n::wrap_html_first(&raw, "<a href=\"/login\"><b>", "</b></a>");
            format!("<div style=\"text-align: center; font-size: 1.2em; margin: 10px;\">\n  {wrapped}\n</div>")
        };
        s += &format!(
            "<form id=\"add_page_comment_form\" style=\"margin-top: 20px;\" action=\"/eportfolios/{id}/entries/{pid}/comments\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}
<h3>{bl_add_c}</h3>
{inner}
</form>"
        );
    }
    s + "</div>\n"
}

fn footer(v: &View, l: &str) -> String {
    let view_orig = h(&crate::i18n::t(l, "eportfolios.show.links.view_original", "View the Original File", &[]));
    let dl_file_raw = crate::i18n::t(l, "eportfolios.show.links.download_file", "Click here to download %{filename}", &[("filename", "\x01")]);
    let dl_file = h(&dl_file_raw).replace('\x01', "<span class=\"filename\">&nbsp;</span>");
    format!(
        "<div style=\"display: none;\">
  <a href=\"/eportfolios/{}/entries/{}/files/%7B%7B%20uuid%20%7D%7D\" class=\"eportfolio_download_url\">&nbsp;</a>
  <div id=\"eportfolio_category_id\">{}</div>
  <div id=\"eportfolio_view_image\" style=\"text-align: center;\">
    <a href=\"#\" class=\"eportfolio_download\" title=\"{view_orig}\"><img src=\"data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=\" class=\"eportfolio_image\"/><a/>
  </div>
  <div id=\"eportfolio_download_file\" style=\"text-align: center;\">
    <a href=\"#\" class=\"eportfolio_download\">{dl_file}</a>
  </div>
</div>\n",
        v.ep.id, v.page.id, v.cat_id
    )
}

/// `eportfolios/_wizard_box.html.erb`.
fn wizard_box(owner_view: bool, ep_id: i64, delete_png: &str, l: &str) -> String {
    let show_me_lbl = h(&crate::i18n::t(l, "eportfolios.show_me", "show me", &[]));
    let show_me = |c: &str| format!("<a href=\"#\" class=\"{c}\"><b>{show_me_lbl}</b></a>");
    let t_html = |key: &str, def: &str, subs: &[(&str, &str)]| -> String {
        let mut placeholders = Vec::with_capacity(subs.len());
        let mut repls = Vec::with_capacity(subs.len());
        for (i, &(k, v)) in subs.iter().enumerate() {
            let tok = format!("\x01{i}\x02");
            placeholders.push((k, tok.clone()));
            repls.push((tok, v));
        }
        let pairs: Vec<(&str, &str)> = placeholders.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut out = h(&crate::i18n::t(l, key, def, &pairs));
        for (tok, v) in repls {
            out = out.replace(&tok, v);
        }
        out
    };
    let mut s = String::from("<div class=\"wizard_options\" >\n");
    if owner_view {
        let hdr = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.getting_started", "Getting Started", &[]));
        s += &format!("<h3>{hdr}</h3>\n");
    } else {
        let hdr = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.instructions", "Using an ePortfolio", &[]));
        s += &format!("<h3>{hdr}</h3>\n");
    }
    s += "<ul class=\"wizard_options_list\">\n";
    let h_intro = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.introduction", "Introduction", &[]));
    let intro_body = t_html(
        "eportfolios.wizard_box.introduction.body",
        "            ePortfolios are a place to demonstrate your work. They are made of\n            sections and pages. The list of sections are along the left side of\n            the window (%{showme1}). Each section can have multiple pages,\n            shown on the right side of the window (%{showme2}).\n",
        &[("showme1", &show_me("sections_list_hover")), ("showme2", &show_me("pages_list_hover"))],
    );
    let h_secs = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.sections", "Portfolio Sections", &[]));
    let secs_b1 = t_html(
        "eportfolios.wizard_box.sections.body1",
        "              Sections are listed along the left side of the window\n              (%{showme1}). Each section can have multiple pages inside of it.\n              To organize or edit a section, click the %{manage_sections}.\n",
        &[("showme1", &show_me("sections_list_hover")), ("manage_sections", "<i class=\"icon-more\"></i>")],
    );
    let secs_b2 = h(&crate::i18n::t(
        l,
        "eportfolios.wizard_box.sections.body2",
        "              You can rename any section by clicking \"Rename\", rearrange sections by clicking \"Move To...\",\n              or delete sections by clicking \"Delete\" in the popup menu.\n",
        &[],
    ));
    let h_pages = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.pages", "Section Pages", &[]));
    let pages_b1 = t_html(
        "eportfolios.wizard_box.pages.body1",
        "              Sections have multiple pages. You can see the list of pages for\n              the current section on the right side of the window (%{showme1}).\n              To organize or edit a page, click the %{manage_pages}.\n",
        &[("showme1", &show_me("pages_list_hover")), ("manage_pages", "<i class=\"icon-more\"></i>")],
    );
    let pages_b2 = h(&crate::i18n::t(
        l,
        "eportfolios.wizard_box.pages.body2",
        "              You can rename any section by clicking \"Rename\", rearrange sections by clicking \"Move To...\",\n              or delete sections by clicking \"Delete\" in the popup menu.\n",
        &[],
    ));
    let secs_b1 = secs_b1.trim();
    let secs_b2 = secs_b2.trim();
    let pages_b1 = pages_b1.trim();
    let pages_b2 = pages_b2.trim();
    s += &format!(
        "<li class=\"option information_step\">
  <a href=\"#\" class=\"header icon-info\">{h_intro}</a>
  <div class=\"details\" style=\"display: none;\">
    {intro_body}
  </div>
</li>
<li class=\"option content_step portfolio_step\">
  <a href=\"#\" class=\"header icon-document\">{h_secs}</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>{secs_b1}</p>
      <p>{secs_b2}</p>
    </div>
  </div>
</li>
<li class=\"option content_step section_step\">
  <a href=\"#\" class=\"header icon-document\">{h_pages}</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>{pages_b1}</p>
      <p>{pages_b2}</p>
    </div>
  </div>
</li>\n"
    );
    if !owner_view {
        let h_pc = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.page_content", "Page Content", &[]));
        let edit_txt = edit_link_text(l);
        let del_alt = h(&crate::i18n::t_inferred(l, "Delete", &[]));
        let del_icon = format!("<img alt=\"{del_alt}\" src=\"{delete_png}\" />");
        let pc_b1 = t_html(
            "eportfolios.wizard_box.page_content.body1",
            "              The content you see on a page is the same content any visitors\n              will see. To edit this content, click the \"%{edit_link_text}\"\n              link (%{showme}) and the page will change to editing mode.\n",
            &[("edit_link_text", &edit_txt), ("showme", &show_me("edit_content_hover"))],
        );
        let pc_b2 = t_html(
            "eportfolios.wizard_box.page_content.body2",
            "                Now you're editing! Rename the page or change commenting\n                options (%{showme1}) if you like. You can save, preview or\n                cancel your changes at any time by clicking the button on the\n                right side (%{showme2}).\n",
            &[("showme1", &show_me("page_settings_hover")), ("showme2", &show_me("page_buttons_hover"))],
        );
        let pc_b3 = t_html(
            "eportfolios.wizard_box.page_content.body3",
            "                Content is divided into subsections, which each have a dotted\n                border. You can delete or edit the contents of a subsection by\n                clicking the %{edit_icon} or %{delete_icon} icons at the top\n                right corner of the subsection.\n",
            &[("edit_icon", "<i class=\"icon-edit\"></i>"), ("delete_icon", &del_icon)],
        );
        let pc_b4 = t_html(
            "eportfolios.wizard_box.page_content.body4",
            "                To add new subsections, find and click the type of content you\n                want to add in the options list on the right side of the page\n                (%{showme}).\n",
            &[("showme", &show_me("page_add_subsection_hover"))],
        );
        let pc_b2 = pc_b2.trim();
        let pc_b3 = pc_b3.trim();
        let pc_b4 = pc_b4.trim();
        s += &format!(
            "<li class=\"option edit_step\">
  <a href=\"#\" class=\"header\">{h_pc}</a>
  <div class=\"details\" style=\"display: none;\">
    {pc_b1}
  </div>
</li>
<li class=\"option editing_mode\" style=\"display: none;\">
  <a href=\"#\" class=\"header\">{h_pc}</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>{pc_b2}</p>
      <p>{pc_b3}</p>
      <p>{pc_b4}</p>
    </div>
  </div>
</li>\n"
        );
    } else {
        let h_subs = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.submissions", "Adding Submissions", &[]));
        let subs_b1 = t_html(
            "eportfolios.wizard_box.submissions.body1",
            "              You may have noticed at the bottom of this page is a list of\n              recent submissions from your classes (%{showme}). You can quickly\n              add submissions to new pages in your portfolio from this page.\n              Just click the submission you want to add and a simple dialog\n              will pop up.\n",
            &[("showme", &show_me("recent_submissions_hover"))],
        );
        let subs_b2 = h(&crate::i18n::t(
            l,
            "eportfolios.wizard_box.submissions.body2",
            "              Great! Now to finish adding the submission, you need to choose\n              which section you'd like to add it to and give the page a name.\n              After you click \"Add Page\" you'll be taken to the new page so you\n              can edit it in more detail if you like.\n",
            &[],
        ));
        s += &format!(
            "<li class=\"option add_step adding_submissions\">
  <a href=\"#\" class=\"header icon-add\">{h_subs}</a>
  <div class=\"details\" style=\"display: none;\">
    {subs_b1}
  </div>
</li>
<li class=\"option adding_submissions_dialog\" style=\"display: none;\">
  <a href=\"#\" class=\"header icon-add\">{h_subs}</a>
  <div class=\"details\" style=\"display: none;\">
    {subs_b2}
  </div>
</li>\n"
        );
    }
    let h_settings = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.settings", "ePortfolio Settings", &[]));
    let settings_body = t_html(
        "eportfolios.wizard_box.settings.body",
        "            To change the settings for your ePortfolio, click the \"ePortfolio\n            Settings\" link (%{showme}). You can rename the portfolio and also\n            change whether it is public or private. Private portfolios are only\n            visible to those to whom you grant access.\n",
        &[("showme", &show_me("eportfolio_settings_hover"))],
    );
    s += &format!(
        "<li class=\"option edit_step\">
  <a href=\"#\" class=\"header icon-settings\">{h_settings}</a>
  <div class=\"details\" style=\"display: none;\">
    {settings_body}
  </div>
</li>\n"
    );
    if owner_view {
        let h_finish = h(&crate::i18n::t(l, "eportfolios.wizard_box.headers.finish", "Let's Do It", &[]));
        let help_txt = help_link_text(l);
        let finish_body = t_html(
            "eportfolios.wizard_box.finish.body",
            "              Ready to get started? You can always get back to this wizard from\n              any page by clicking the \"%{help_link_text}\" link you'll\n              see there.\n",
            &[("help_link_text", &help_txt)],
        );
        let view_port = h(&crate::i18n::t(l, "eportfolios.wizard_box.links.portfolio", "View the Portfolio", &[]));
        s += &format!(
            "<li class=\"option publish_step\">
  <a href=\"#\" class=\"header icon-arrow-right\">{h_finish}</a>
  <div class=\"details\" style=\"display: none;\">
    {finish_body}
    <div style=\"text-align: center; font-size: 1.2em;\">
      <b><a href=\"/eportfolios/{ep_id}?view=preview\">{view_port}</a></b>
    </div>
  </div>
</li>\n"
        );
    }
    let step_lbl = h(&crate::i18n::t(l, "step", "Step", &[]));
    s + &format!(
        "</ul>
</div>
<div class=\"wizard_details\">
  <div>
    <h3 class=\"header\" style=\"display: none;\">{step_lbl}</h3>
    <div style=\"text-align: center; font-size: 1.5em; margin-top: 5px;\">
      <a class=\"link\">&nbsp;</a>
    </div>
  </div>
</div>
<div class=\"clear\"></div>\n"
    )
}

/// One of `EportfolioEntry#content_sections`.
struct Section {
    blank: bool,
    kind: Option<String>,
    body: Option<String>,
    submission: Option<String>,
    preview: Option<(i64, String)>,
    attachment: Option<String>,
    attachment_file: Option<(String, String, bool)>,
}

impl Section {
    /// The partial displays both raw IDs, but only looks up the resource
    /// selected by section_type. String#[] returns its matching substring.
    fn load(item: &canvas_core::yaml::Value) -> Result<Self, Fallback> {
        use canvas_core::yaml::Value as Yaml;
        let get = |name: &str| {
            if let Yaml::Str(text) = item {
                return text.contains(name).then(|| name.to_owned());
            }
            match item.get(name)? {
                Yaml::Nil | Yaml::Bool(false) => None,
                Yaml::Str(t) => Some(t.clone()),
                v => Some(crate::api::raised::ruby_inspect_yaml(v)),
            }
        };
        let kind = get("section_type");
        let body = match kind.as_deref() {
            None | Some("rich_text" | "html") => get("content")
                .map(|c| crate::user_content::sanitize(&c)).transpose()?,
            _ => Some(String::new()),
        };
        Ok(Self {
            blank: matches!(item, Yaml::Nil | Yaml::Bool(false)),
            kind,
            body,
            submission: get("submission_id"),
            attachment: get("attachment_id"),
            preview: None,
            attachment_file: None,
        })
    }
}

fn section_error(message: String) -> Fallback {
    Fallback::raised("ActionView::Template::Error", format!("{message} caused by {message}"))
}

/// `content_sections` and the textarea's `content.to_s` (Ruby 3.4 `inspect`).
fn parse_sections(raw: Option<&str>) -> Result<(Vec<Section>, String), Fallback> {
    use crate::api::raised::ruby_inspect_yaml;
    use canvas_core::yaml::Value as Yaml;
    let Some(raw) = raw else { return Ok((vec![], String::new())) };
    if !raw.starts_with("---") {
        return Ok((vec![Section::load(&Yaml::Str(raw.to_string()))?], raw.to_string()));
    }
    match crate::api::raised::yaml(raw)? {
        Yaml::Nil => Ok((vec![], String::new())),
        Yaml::Bool(false) => Ok((vec![], "false".into())),
        Yaml::Str(t) => Ok((vec![Section::load(&Yaml::Str(t.clone()))?], t)),
        Yaml::Array(items) => {
            let mut sections = Vec::with_capacity(items.len());
            let mut inspected = Vec::with_capacity(items.len());
            for item in items {
                inspected.push(crate::api::raised::ruby_inspect_yaml(&item));
                match item {
                    Yaml::Nil | Yaml::Bool(false) | Yaml::Str(_) | Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) => {
                        sections.push(Section::load(&item)?);
                    }
                    // The partial indexes each section with a string key.
                    Yaml::Array(_) | Yaml::Int(_) => {
                        return Err(section_error("no implicit conversion of String into Integer".into()));
                    }
                    _ => return Err(section_error(format!("undefined method '[]' for {}", crate::api::raised::ruby_inspect_yaml(&item)))),
                }
            }
            Ok((sections, format!("[{}]", inspected.join(", "))))
        }
        Yaml::Hash(pairs) | Yaml::HashWithIndifferentAccess(pairs) if pairs.is_empty() => Ok((vec![], "{}".into())),
        Yaml::Hash(_) | Yaml::HashWithIndifferentAccess(_) => {
            Err(section_error("no implicit conversion of String into Integer".into()))
        }
        value => Err(section_error(format!("undefined method 'map' for {}", crate::api::raised::ruby_inspect_yaml(&value)))),
    }
}
