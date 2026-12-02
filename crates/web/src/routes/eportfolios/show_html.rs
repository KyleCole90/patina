//! `GET /eportfolios/:id` as HTML (`eportfolios#show`, `show.html.erb`).
//!
//! Serves the owner's dashboard and the page view of a portfolio's first page
//! for the shapes Rails renders deterministically. The owner's file list
//! (no `ORDER BY`), recent submissions, filled page sections, page comments,
//! spam states and the deprecation notice go to Rails.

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
use crate::routes::auth::session_cookie::SessionVal;

pub(super) async fn html_show(
    State(app): State<AppState>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    let raw = params.first().map(|(_, v)| v.clone()).unwrap_or_default();
    let headers = req.headers().clone();
    page::serve(app, req, move |r| show_page(r, raw, Pick::First, headers)).await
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
    let headers = req.headers().clone();
    page::serve(app, req, move |r| show_page(r, raw, pick, headers)).await
}

/// `eportfolio_entries#show` (`/eportfolios/:eportfolio_id/entries/:id`):
/// the same `eportfolios/show` page on the entry selected by numeric id.
pub(super) async fn html_entry_show(
    State(app): State<AppState>,
    Path((eportfolio_id, entry_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| show_page(r, eportfolio_id, Pick::EntryId(entry_id), headers)).await
}

/// Which category and page the show page opens on.
enum Pick {
    First,
    Category(String),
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
    manage: bool,
    update: bool,
    templates: Templates,
    /// `@page.page_comments`: `(id, message, user name, created_at)`.
    comments: Vec<(i64, Option<String>, Option<String>, chrono::NaiveDateTime)>,
    now: chrono::NaiveDateTime,
    /// The session `params[:verifier]` rewrote, as a `Set-Cookie` value.
    session_cookie: Option<axum::http::HeaderValue>,
}

async fn show_page(req: Req, raw: String, pick: Pick, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call, &raw, &pick, &headers).await;
    let Call { ctx, params, .. } = call;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    render(&req, view?).await
}

async fn load(call: &Call, raw: &str, pick: &Pick, headers: &axum::http::HeaderMap) -> Result<View, Fallback> {
    let mut e = Env::new(call, false, false).await?;
    if matches!(e.root_settings.get("enable_eportfolios"), Some(yaml_rust2::Yaml::Boolean(true))) {
        return Err(Fallback("eportfolio deprecation notice flag"));
    }
    if matches!(pick, Pick::EntryId(_)) && e.me().is_none() {
        return Err(Fallback("eportfolio_entries#show require_user"));
    }
    let id = e.local_id(raw)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
        return Err(Fallback("non-API 404 error page"));
    };
    // `session[:eportfolio_ids]`, which the read right checks
    let mut session = super::session_eportfolio_ids(call, headers)?;
    let verified = call.params.get("verifier").is_some() && call.params.get("verifier") == ep.uuid.as_deref();
    let session_cookie = if verified {
        // `session[:eportfolio_ids] << @portfolio.id`, a fresh `permissions_key`
        let (sess, ids) = session.as_mut().ok_or(Fallback("verifier writes session"))?;
        if !call.ctx.app.test_mode {
            return Err(Fallback("verifier writes session"));
        }
        ids.push(ep.id);
        sess.set("eportfolio_ids", SessionVal::Array(ids.iter().map(|&i| SessionVal::Int(i)).collect()));
        sess.set_str("permissions_key", &crate::file_store::generate_uuid_v4_like());
        sess.delete("flash");
        let key = call.ctx.app.cookie_key.as_ref().ok_or(Fallback("verifier writes session"))?;
        Some(sess.to_set_cookie(key, call.ctx.clock.now().timestamp()))
    } else {
        None
    };
    e.session_ep_ids = session.map(|(_, ids)| ids);
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        return Err(Fallback("eportfolio unauthorized HTML"));
    }
    if ep.spam_status.is_some() {
        return Err(Fallback("eportfolio spam status HTML"));
    }
    let moderate = e.ep_grants(&facts, &ep, "moderate").await?;
    if moderate {
        return Err(Fallback("eportfolio moderation forms HTML"));
    }
    let manage = e.ep_grants(&facts, &ep, "manage").await?;
    let update = e.ep_grants(&facts, &ep, "update").await?;
    if !matches!(pick, Pick::EntryId(_)) {
        e.ensure_defaults(&ep).await?;
    }
    let me = e.me();
    // ENV `owner_view`; only `eportfolios#show` also sets `@owner_view` for the template
    let env_owner_view = me == Some(ep.user_id) && call.params.get("view") != Some("preview");
    let owner_view = env_owner_view && matches!(pick, Pick::First);
    let mut templates = Templates::default();
    // only the page view renders the editing templates
    if manage && !owner_view {
        // `@files`, `@folders` and `@recent_submissions` for the editing templates
        let me = me.ok_or(Fallback("manage without a user"))?;
        templates = editing_templates(e.pool, me, &call.ctx.clock.now_naive(), ep.id).await?;
    }
    let cats = store::list_categories(e.pool, ep.id).await?;
    // `eportfolio_categories#show` on an empty category: an updater gets a
    // fresh "New Page" (`@portfolio.eportfolio_entries.create`)
    if let Pick::Category(slug) = pick
        && update
        && let [cat] = cats.iter().filter(|c| c.slug.as_deref() == Some(slug.as_str())).collect::<Vec<_>>().as_slice()
        && store::list_entries_for_category(e.pool, cat.id).await?.is_empty()
    {
        if ep.spam_status.is_none() {
            e.check_spam_settings_empty(true).await?;
        }
        let now = e.now();
        let pos = store::next_entry_position(e.pool, cat.id).await?;
        store::create_entry(e.pool, ep.id, cat.id, pos, "New Page", Some(true), Some(true), "new-page", None, now)
            .await?;
        store::touch_eportfolio(e.pool, ep.id, now).await?;
    }
    let mut structure = Vec::with_capacity(cats.len());
    for c in cats {
        let entries = store::list_entries_for_category(e.pool, c.id).await?;
        structure.push((c, entries));
    }
    let by_slug = |slug: &str| {
        let hits: Vec<_> = structure.iter().filter(|(c, _)| c.slug.as_deref() == Some(slug)).collect();
        match hits.as_slice() {
            [one] => Ok(*one),
            [] => Err(Fallback("eportfolio named category missing")),
            _ => Err(Fallback("eportfolio named category slug ties")),
        }
    };
    let (cat, page) = match pick {
        Pick::First => {
            let (cat, entries) = structure.first().ok_or(Fallback("eportfolio without a category"))?;
            (cat, entries.first().cloned().ok_or(Fallback("eportfolio category without a page"))?)
        }
        Pick::Category(slug) => {
            let (cat, entries) = by_slug(slug)?;
            (cat, entries.first().cloned().ok_or(Fallback("eportfolio category without a page"))?)
        }
        Pick::Entry(cslug, eslug) => {
            let (cat, entries) = by_slug(cslug)?;
            let hits: Vec<_> = entries.iter().filter(|e| e.slug.as_deref() == Some(eslug.as_str())).collect();
            let [one] = hits.as_slice() else { return Err(Fallback("eportfolio named page missing or ambiguous")) };
            // its content renders with the legacy math handling
            if one.content.as_deref().is_some_and(|c| c.contains("equation")) {
                return Err(Fallback("eportfolio named page legacy math content"));
            }
            (cat, (*one).clone())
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
                return Err(Fallback("eportfolio entry by id missing"));
            };
            if one.content.as_deref().is_some_and(|c| c.contains("equation")) {
                return Err(Fallback("eportfolio entry by id legacy math content"));
            }
            (cat, one)
        }
    };
    let (mut sections, textarea) = parse_sections(page.content.as_deref())?;
    // a submission section's preview iframe, for the owner's own submission
    for sec in &mut sections {
        if let Section::Rich(r) = sec
            && let Some((_, sid)) = r.submission
            && let Some(title) = store::owner_submission_assignment_title(e.pool, ep.user_id, sid).await?
        {
            let title = h(&format!("{} preview", title.unwrap_or_default()));
            r.body = format!(
                "<iframe class=\"submission_preview\" src=\"/eportfolios/{}/entries/{}/submissions/{sid}\" style=\"border: 1px solid #aaa; width: 100%; height: 300px; display: block; margin-left: auto; margin-right: auto;\" title=\"{title}\">\n          </iframe>",
                ep.id, page.id
            );
        }
    }
    if !owner_view {
        // `page_section["content"]` on a String is a substring lookup
        if sections.iter().any(|s| match s {
            Section::Text(t) => ["section_type", "content", "attachment_id", "submission_id"].iter().any(|k| t.contains(k)),
            Section::Rich(_) => false,
        }) {
            return Err(Fallback("eportfolio string section lookup"));
        }
        if me.is_none() && page.allow_comments == Some(true) {
            return Err(Fallback("eportfolio page comment login link"));
        }
    }
    let comments = if owner_view { vec![] } else { store::entry_page_comments(e.pool, page.id).await? };
    if comments.windows(2).any(|w| w[0].3 == w[1].3) {
        return Err(Fallback("eportfolio page comments created_at ties"));
    }
    let entry_count = store::list_entries_for_eportfolio(e.pool, ep.id).await?.len();
    Ok(View {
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
        manage,
        update,
        templates,
        comments,
        now: call.ctx.clock.now_naive(),
        session_cookie,
        ep,
    })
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

async fn editing_templates(pool: &canvas_db::PgPool, me: i64, now: &chrono::NaiveDateTime, ep_id: i64) -> Result<Templates, Fallback> {
    // `@current_user.attachments.to_a` has no order
    let files = store::user_attachments(pool, me).await?;
    if files.len() > 1 {
        return Err(Fallback("eportfolio owner files list order"));
    }
    let mut t = Templates::default();
    for (id, uuid, ..) in &files {
        t.file_uuids += &format!("<div id=\"file_uuid_{id}\">{}</div>\n", h(uuid.as_deref().unwrap_or("")));
    }
    let active: Vec<_> = files.iter().filter(|f| f.2.as_deref() == Some("available")).collect();
    if active.is_empty() {
        t.file_list = "<b>No Files Uploaded</b>".into();
    } else {
        let folders = store::user_active_folders(pool, me).await?;
        if folders.iter().any(|f| f.3 == Some(true) || f.4.is_some() || f.5.is_some()) {
            return Err(Fallback("eportfolio owner folder lock"));
        }
        let roots: Vec<_> = folders.iter().filter(|f| f.2.is_none()).collect();
        if roots.windows(2).any(|w| w[0].1 == w[1].1) {
            return Err(Fallback("eportfolio owner folder name ties"));
        }
        // `files/_nested_content`: subfolders and files come back in no order
        fn tree(
            out: &mut String,
            items: &[(bool, i64, String, String)],
            folders: &[(i64, Option<String>, Option<i64>, Option<bool>, Option<chrono::NaiveDateTime>, Option<chrono::NaiveDateTime>)],
            files: &[OwnerFile],
        ) -> Result<(), Fallback> {
            out.push_str("<ul>\n");
            for (is_file, id, name, mime) in items {
                let kind = if *is_file { "file" } else { "folder" };
                out.push_str(&format!(
                    "<li class=\"{kind}  {mime} {kind}_{id}\">\n<span class=\"id\" style=\"display: none;\">{id}</span>\n<span class=\"text name\">{}</span>\n",
                    h(name)
                ));
                if !*is_file {
                    let subs: Vec<_> = folders.iter().filter(|f| f.2 == Some(*id)).collect();
                    let fs: Vec<_> = files.iter().filter(|f| f.5 == Some(*id) && f.2.as_deref() != Some("deleted")).collect();
                    if subs.len() > 1 || fs.len() > 1 {
                        return Err(Fallback("eportfolio owner files list order"));
                    }
                    let mut children: Vec<(bool, i64, String, String)> =
                        subs.iter().map(|f| (false, f.0, f.1.clone().unwrap_or_default(), "folder".to_string())).collect();
                    children.extend(fs.iter().map(|f| {
                        (true, f.0, f.3.clone().unwrap_or_default(), canvas_serializers::attachment::mime_class(f.4.as_deref()).to_string())
                    }));
                    tree(out, &children, folders, files)?;
                }
                out.push_str("</li>\n");
            }
            out.push_str("</ul>\n");
            Ok(())
        }
        let items: Vec<(bool, i64, String, String)> =
            roots.iter().map(|f| (false, f.0, f.1.clone().unwrap_or_default(), "folder".to_string())).collect();
        t.file_list = "<b></b>\n".into();
        tree(&mut t.file_list, &items, &folders, &files)?;
    }
    let subs = store::user_recent_submissions(pool, me).await?;
    if subs.windows(2).any(|w| w[0].6 == w[1].6) {
        return Err(Fallback("eportfolio recent submissions created_at ties"));
    }
    if subs.iter().any(|s| s.5.as_deref().is_some_and(|a| !a.trim().is_empty())) {
        return Err(Fallback("eportfolio recent submission attachments"));
    }
    if !subs.is_empty() {
        let mut out = String::new();
        for (sid, title, course, submitted, updated, _, _) in &subs {
            let label = format!("{}, {}", h(title.as_deref().unwrap_or("")), h(course.as_deref().unwrap_or("")));
            out += &format!(
                "<li class=\"submission \" id=\"submission_{sid}\">
  <a href=\"/eportfolios/{ep_id}/entries/{{PAGE}}/submissions/{sid}\" style=\"display: none;\" class=\"submission_info\">{label}</a>
  <span role=\"button\" class=\"Button Button--link\" style=\"font-size: 1.2em;\" tabindex=\"0\">{label}<span class=\"screenreader-only\">click to select</span></span>
  <div style=\"float: right; font-size: 0.8em; color: #aaa; margin-right: 20px; margin-top: 0.5em;\">{}</div>
  <div style=\"font-size: 0.8em; color #aaa; margin-left: 20px;\"></div>
  <div class=\"clear\"></div>
</li>\n",
                super::user_index_html::datetime_string(submitted.unwrap_or(*updated), *now),
            );
        }
        t.submissions = Some(out);
    }
    Ok(t)
}

async fn render(req: &Req, mut v: View) -> Result<Response, Fallback> {
    let session_cookie = v.session_cookie.take();
    let shell = if req.ctx.login.is_some() { Shell::load(req).await? } else { Shell::load_anonymous(req).await? };
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let assets = page::assets::get().map_err(Fallback)?;
    let img = |p: &str| assets.url_for(p).ok_or(Fallback("eportfolio image asset"));
    let (move_png, delete_png, loader_gif) =
        (img("images/move.png")?, img("images/delete.png")?, img("images/ajax-loader-bar.gif")?);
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
        env.insert("show_eportfolio_deprecation_notice".into(), json!(false));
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
        crumbs.push(Crumb::text("Welcome to Your ePortfolio"));
    } else if let Some(cs) = &v.cat_slug {
        crumbs.push(Crumb::link(v.cat_name.clone(), format!("/eportfolios/{}/{cs}", ep.id)));
        if let Some(ps) = v.page.slug.as_deref().filter(|s| !s.is_empty()) {
            crumbs.push(Crumb::link(page_name.clone(), format!("/eportfolios/{}/{cs}/{ps}", ep.id)));
        }
    }
    let uuid = ep.uuid.clone().unwrap_or_default();
    let head_extra = if v.entry_pick {
        String::new()
    } else if v.update {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Eportfolio Atom Feed\" href=\"/feeds/eportfolios/{}.atom?verifier={}\" />",
            ep.id,
            h(&uuid)
        )
    } else if ep.public == Some(true) {
        format!(
            "<link rel=\"alternate\" type=\"application/atom+xml\" title=\"Eportfolio Atom Feed\" href=\"/feeds/eportfolios/{}.atom\" />",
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
        owner_content(&v, &origin, &uuid, &csrf)
    } else {
        let quota = canvas_db::files_store::get_quota(pool, "User", shell.user.id, Some(shell.site_admin)).await?.0;
        page_content(&v, &origin, &move_png, &loader_gif, quota, &csrf)
    };
    let content = format!("<div id=\"eportfolio_portal_mount\"></div>\n{content}{}", footer(&v));

    let page = Page {
        // `use_new_math_equation_handling?` is false in `eportfolio_entries`
        legacy_math: v.entry_pick,
        title: Some(format!("{}: {}: {}", page_name, v.cat_name, ep_name)),
        js_bundles: vec!["eportfolio", "eportfolios_wizard_box"],
        deferred_js_bundles: vec!["eportfolios_wizard_box"],
        css_bundles: if v.entry_pick {
            vec!["instructure_eportfolio", "tinymce"]
        } else {
            vec!["tinymce"]
        },
        env,
        crumbs,
        content,
        left_side: Some("<div id='section_list_mount'></div>".into()),
        right_side: Some(right_side(&v)),
        wizard_box: Some(wizard_box(v.owner_view, ep.id, &delete_png)),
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

const EDIT_LINK_TEXT: &str = "<i class=\"icon-edit\"></i> Edit This Page";
const HELP_LINK_TEXT: &str = "<i class=\"icon-question\"></i> How Do I...?";

fn right_side(v: &View) -> String {
    let editing = v.manage && !v.owner_view;
    let mut s = String::from("<div id=\"page_sidebar\">\n");
    if editing {
        s += &format!("<div class=\"rs-margin-bottom\"><a href=\"#\" class=\"wizard_popup_link\">{HELP_LINK_TEXT}</a></div>\n");
    }
    s += "<div id=\"section_pages\"><div id='page_list_mount'></div></div>\n";
    if editing {
        s += &format!(
            "<div class=\"edit_content_link_holder\">
  <a href=\"#\" class=\"edit_content_link btn button-sidebar-wide\">{EDIT_LINK_TEXT}</a>
  <a href=\"/eportfolios/{}\" class=\"icon-arrow-left\">Back to Portfolio Dashboard</a>
</div>
<div id=\"edit_page_sidebar\">
  <h2 class=\"header\">Add Content</h2>
  <div>
    <ul>
      <li><a class=\"add_content_link add_rich_content_link\" href=\"#\">Rich Text Content</a></li>
      <li><a class=\"add_content_link add_html_link\" href=\"#\">HTML/Embedded Content</a></li>
      <li><a class=\"add_content_link add_submission_link\" href=\"#\">Course Submission</a></li>
      <li><a class=\"add_content_link add_file_link\" href=\"#\">Image/File Upload</a></li>
    </ul>
    <div id=\"side_button_mount\"></div>
  </div>
</div>\n",
            v.ep.id
        );
    }
    s + "</div>"
}

fn owner_content(v: &View, origin: &str, uuid: &str, csrf: &str) -> String {
    let id = v.ep.id;
    let mut s = String::from(
        "<h2>Welcome to Your ePortfolio</h2>
<p>If this is your first time here, you may want to pop up the wizard and see
    how best to get started. Otherwise you can quickly add recent submissions
    or just jump straight to the portfolio.</p>
<ul class=\"unstyled_list\" style=\"padding-left: 20px; margin-bottom: 20px; line-height: 1.8em; font-size: 1.2em;\">
  <li><a href=\"?view=wizard_box\" class=\"wizard_popup_link icon-question\">Getting Started Wizard</a></li>
  <li><a href=\"?view=preview\" class=\"icon-arrow-right\">Go to the Actual ePortfolio</a></li>
</ul>\n",
    );
    if v.ep.public == Some(true) {
        s += "<h3>Your ePortfolio is Public</h3>
<p>That means anyone who knows the address of your portfolio can view it.
      You can make your portfolio private by *changing your portfolio
      settings*.</p>\n";
    } else {
        let u = h(uuid);
        s += &format!(
            "<h3>Your ePortfolio is Private</h3>
<p>That means people can&#39;t find it or even view it without permission. You
      can see it since it&#39;s your portfolio, but if you want to let anybody else
      see it, you&#39;ll need to copy and share the following special link so
      they can access your portfolio:</p>
<p>
Copy and share this link to give others access to your private ePortfolio:<br />
  <a href=\"/eportfolios/{id}?verifier={u}\" id=\"eportfolio_share_link\" style=\"overflow-wrap: break-word;\">
    {origin}/eportfolios/{id}?verifier={u}
  </a>
</p>\n"
        );
    }
    s += "<h3>Recent Submissions</h3>\n<div id=\"recent_submission_mount\"></div>\n<ul id=\"eportfolio_structure\" style=\"display: none;\">\n";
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
    let pages = if v.entry_count == 1 {
        "You currently have 1 page in this ePortfolio. Are you sure you want to delete the entire ePortfolio?".to_string()
    } else {
        format!(
            "You currently have {} pages in this ePortfolio. Are you sure you want to delete the entire ePortfolio?",
            v.entry_count
        )
    };
    s += &format!(
        "<div style=\"text-align: left; font-size: 1.2em; margin: 30px 10px 0;\">
  <a href=\"/eportfolios/{id}/export\" class=\"download_eportfolio_link icon-zipped\">Download the contents of this ePortfolio as a zip file</a>
  <div style=\"display: none; font-size: 1.2em;\" id=\"downloading_eportfolio_message\">
    <span class=\"message\">Collecting ePortfolio resources. This may take a while if you have a lot of files in your ePortfolio.</span>
    <div style=\"margin: 20px 10px;\"><div id=\"export_progress\"></div></div>
  </div>
</div>
<div style=\"text-align: left; font-size: 1.2em; margin: 30px 10px 0;\">
  <a href=\"{origin}/eportfolios/{id}\" class=\"delete_eportfolio_link icon-trash\">Delete this ePortfolio</a>
</div>
<form id=\"delete_eportfolio_form\" style=\"margin-top: 20px; margin-left: 20px; display: none;\" action=\"{origin}/eportfolios/{id}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"delete\" autocomplete=\"off\" />{csrf}
  {pages}
  <div class=\"button-container\">
    <button type=\"submit\" class=\"btn\">Delete ePortfolio</button>
    <button type=\"button\" class=\"btn button-secondary delete_eportfolio_link\">Cancel</button>
  </div>
</form>"
    );
    s
}

fn section_html(idx: &str, section: Option<&Section>, move_png: &str) -> String {
    let (type_name, body) = match section {
        None => ("Rich Text Content", String::new()),
        Some(Section::Text(_)) => ("", "Nothing Entered Yet".to_string()),
        Some(Section::Rich(r)) => (r.type_name, r.body.clone()),
    };
    let stype = match section {
        Some(Section::Rich(r)) => r.stype.as_str(),
        _ => "rich_text",
    };
    let (read_only, submission_id) = match section {
        Some(Section::Rich(RichSection { submission: Some((raw, _)), .. })) => ("read_only", h(raw)),
        _ => ("", "&nbsp;".to_string()),
    };
    format!(
        "<div class=\"section {read_only}\" id=\"page_section_{idx}\">
  <a href=\"#\" class=\"move_link no-hover\" title=\"Drag to rearrange sections\"><img alt=\"Drag to rearrange sections\" src=\"{move_png}\" /></a>
  <div class=\"section_type_name\">{type_name}</div>
  <div class=\"links\">
    <a href=\"#\" class=\"delete_page_section_link no-hover\" title=\"Delete this section\"><i class=\"icon-trash standalone-icon\"></i></a>
  </div>
  <div class=\"section_content\">{body}</div>
  <div style=\"display: none;\">
    <span class=\"section_type\">{stype}</span>
    <span class=\"attachment_id\">&nbsp;</span>
    <span class=\"submission_id\">{submission_id}</span>
  </div>
</div>\n"
    )
}

fn page_content(v: &View, origin: &str, move_png: &str, loader_gif: &str, quota: i64, csrf: &str) -> String {
    let (id, pid) = (v.ep.id, v.page.id);
    let mut s = String::new();
    if v.manage {
        s += &format!(
            "<div style=\"float: right; display: none;\"><a href=\"#\" class=\"edit_content_link icon-edit\">{EDIT_LINK_TEXT}</a></div>\n"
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
        s += &section_html(&i.to_string(), Some(sec), move_png);
    }
    let allow = v.page.allow_comments == Some(true);
    let show = v.page.show_comments == Some(true);
    let checked = |b: bool| if b { " checked=\"checked\"" } else { "" };
    let textarea = h(&v.textarea);
    s += &format!(
        "</div>
<div class=\"form_content\">
  <input name=\"eportfolio_entry[allow_comments]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"allow_comments\" type=\"checkbox\" value=\"1\"{} name=\"eportfolio_entry[allow_comments]\" id=\"eportfolio_entry_allow_comments\" />
  <label for=\"eportfolio_entry_allow_comments\">Allow Comments on this Page</label>
  <div style=\"margin-left: 40px;\" class=\"show_comments_box {}\">
    <input name=\"eportfolio_entry[show_comments]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" /><input class=\"show_comments\" type=\"checkbox\" value=\"1\"{} name=\"eportfolio_entry[show_comments]\" id=\"eportfolio_entry_show_comments\" />
    <label for=\"eportfolio_entry_show_comments\">Make Comments Public</label>
  </div>
</div>
<div id=\"page_button_mount\"></div>
<table class=\"formtable\" style=\"width: 100%; display: none;\">
  <tr>
    <td colspan=\"2\">
      <div style=\"text-align: right; margin-right: 5%; font-size: 0.8em;\">
        <a href=\"#\" class=\"switch_views_link\">HTML Editor</a>
        <a href=\"#\" class=\"switch_views_link\" style=\"display:none;\">Rich Content Editor</a>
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
    s += &section_html("blank", None, move_png);
    if v.manage {
        let quota = crate::file_store::number_to_human_size(quota);
        s += &format!(
            "<div id=\"edit_content_templates\" style=\"display: none;\">
  <div class=\"edit_rich_text_content form_content\" style=\"display: none;\">
    <textarea class=\"edit_section\" id=\"edit_section_blank\" style=\"width: 95%; margin-left: auto; margin-right: auto; height: 200px;\"></textarea>
  </div>
  <div class=\"edit_html_content form_content\" style=\"display: none;\">
    Copy and paste your HTML code into the box below:<br/>
    <textarea class=\"edit_section\" id=\"edit_html_section_blank\" style=\"width: 95%; margin-left: auto; margin-right: auto; height: 150px;\"></textarea>
  </div>
  <div class=\"edit_submission_content form_content\" style=\"display: none;\">
    Select an assignment submission to embed in this page:<br/>
{submissions}
    <div class='button-container button-container-right-aligned clearfix'>
      <button type=\"button\" class=\"cancel_content_button btn button-secondary btn-small\">Cancel</button>
      <button type=\"button\" class=\"select_submission_button btn btn-primary btn-small\">Select Submission</button>
    </div>
  </div>
  <div class=\"edit_attachment_content form_content\" style=\"display: none;\">
    <div style=\"width: 400px; margin: 0 auto; text-align: left;\">
      Select a file to include on this page:<br/>
      <div class=\"file_list\" style=\"margin-left: 50px; max-height: 200px; overflow: auto;\">
        {file_list}
      </div><br/>
      Or upload a new file:<br/>
      <input class=\"file_upload\" style=\"padding-left: 50px;\" type=\"file\" name=\"attachment[uploaded_data]\" id=\"attachment_uploaded_data\" />
      <div style=\"font-size: 0.8em; margin-left: 20px;\">{quota} user file quota applies</div>
    </div>
    <div class='button-container button-container-right-aligned'>
      <button type=\"button\" class=\"upload_file_button btn btn-small\">Select/Upload File</button>
      <button type=\"button\" class=\"cancel_content_button btn btn-small\">Cancel</button>
    </div>
  </div>
  <div class=\"loading_submission\" style=\"text-align: center;\">
    <img alt=\"\" src=\"{loader_gif}\" /><br/>
    Loading Submission:<span class=\"submission_name\">&nbsp;</span>...
  </div>
  <div class=\"uploading_file\" style=\"text-align: center;\">
    <img alt=\"\" src=\"{loader_gif}\" /><br/>
    Uploading:<span class=\"file_name\">&nbsp;</span>...
  </div>
  <form id=\"upload_file_form\" action=\"#\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}
</form>  <iframe class=\"submission_preview\" style=\"border: 1px solid #aaa; width: 95%; height: 300px; display: block; margin-left: auto; margin-right: auto;\" src=\"about:blank\" title=\"Preview\">
  </iframe>
</div>
<div style=\"display: none;\">
{file_uuids}</div>\n",
            file_list = v.templates.file_list,
            file_uuids = v.templates.file_uuids,
            submissions = match &v.templates.submissions {
                None => "<div style=\"margin: 5px 20px;\">No Submissions Found</div>\n<ul class=\"submission_list\">\n</ul>".to_string(),
                Some(items) => format!("<ul class=\"submission_list\">\n{}</ul>", items.replace("{PAGE}", &pid.to_string())),
            },
        );
    }
    // `#page_comments_holder`
    let heading_style = if show || allow || v.update { "" } else { "display: none;" };
    s += &format!(
        "<div id=\"page_comments_holder\" style=\"margin-top: 50px;\">\n<h2 style=\"{heading_style}\">Page Comments</h2>\n"
    );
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
                h(name.as_deref().unwrap_or("Anonymous")),
                super::user_index_html::datetime_string(*at, v.now),
                h(msg.as_deref().unwrap_or("")),
            ),
            None => ("{{ blank }}".to_string(), "display: none;", "&nbsp;".into(), "&nbsp;".into(), "&nbsp;".into()),
        };
        format!(
            "<div class=\"comment\" id=\"comment_{cid}\" style=\"{style} border: 0px solid #aaa; margin-bottom: 10px;\">
  <div class=\"user_name pull-left\">{name}</div>
  <div style=\"float: right;\">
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
            s += "<p>Right now only you can see the comments for this page. You can make the
        comments public if you like by <a href=\"#\" class=\"edit_content_link\"><b>changing the settings for this page</b></a>.</p>\n";
        }
        s += "<div id=\"page_comments\" style=\"padding: 5px 20px;\">\n";
        if v.comments.is_empty() {
            s += "No Comments\n";
        }
        for c in &v.comments {
            s += &comment_html(Some(c));
        }
        s += "</div>\n";
        s += &comment_html(None);
    } else if allow {
        s += "<p>Comments for this page are private. You can make comments, but only the
      portfolio&#39;s owner will be able to see them.</p>\n";
    }
    if allow {
        s += &format!(
            "<form id=\"add_page_comment_form\" style=\"margin-top: 20px;\" action=\"/eportfolios/{id}/entries/{pid}/comments\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}
<h3>Add a New Comment:</h3>
<textarea style=\"width: 400px; height: 75px;\" name=\"page_comment[message]\" id=\"page_comment_message\">\n</textarea>
<div class=\"button-container\">
  <button type=\"submit\" class=\"btn btn-primary\"><i class=\"icon-discussion\"></i> Add Comment</button>
</div>
</form>"
        );
    }
    s + "</div>\n"
}

fn footer(v: &View) -> String {
    format!(
        "<div style=\"display: none;\">
  <a href=\"/eportfolios/{}/entries/{}/files/%7B%7B%20uuid%20%7D%7D\" class=\"eportfolio_download_url\">&nbsp;</a>
  <div id=\"eportfolio_category_id\">{}</div>
  <div id=\"eportfolio_view_image\" style=\"text-align: center;\">
    <a href=\"#\" class=\"eportfolio_download\" title=\"View the Original File\"><img src=\"data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=\" class=\"eportfolio_image\"/><a/>
  </div>
  <div id=\"eportfolio_download_file\" style=\"text-align: center;\">
    <a href=\"#\" class=\"eportfolio_download\">Click here to download <span class=\"filename\">&nbsp;</span></a>
  </div>
</div>\n",
        v.ep.id, v.page.id, v.cat_id
    )
}

/// `eportfolios/_wizard_box.html.erb`.
fn wizard_box(owner_view: bool, ep_id: i64, delete_png: &str) -> String {
    let show_me = |c: &str| format!("<a href=\"#\" class=\"{c}\"><b>show me</b></a>");
    let mut s = String::from("<div class=\"wizard_options\" >\n");
    s += if owner_view { "<h3>Getting Started</h3>\n" } else { "<h3>Using an ePortfolio</h3>\n" };
    s += "<ul class=\"wizard_options_list\">\n";
    s += &format!(
        "<li class=\"option information_step\">
  <a href=\"#\" class=\"header icon-info\">Introduction</a>
  <div class=\"details\" style=\"display: none;\">
    ePortfolios are a place to demonstrate your work. They are made of
            sections and pages. The list of sections are along the left side of
            the window ({}). Each section can have multiple pages,
            shown on the right side of the window ({}).
  </div>
</li>
<li class=\"option content_step portfolio_step\">
  <a href=\"#\" class=\"header icon-document\">Portfolio Sections</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>Sections are listed along the left side of the window
              ({}). Each section can have multiple pages inside of it.
              To organize or edit a section, click the <i class=\"icon-more\"></i>.</p>
      <p>You can rename any section by clicking &quot;Rename&quot;, rearrange sections by clicking &quot;Move To...&quot;,
              or delete sections by clicking &quot;Delete&quot; in the popup menu.</p>
    </div>
  </div>
</li>
<li class=\"option content_step section_step\">
  <a href=\"#\" class=\"header icon-document\">Section Pages</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>Sections have multiple pages. You can see the list of pages for
              the current section on the right side of the window ({}).
              To organize or edit a page, click the <i class=\"icon-more\"></i>.</p>
      <p>You can rename any section by clicking &quot;Rename&quot;, rearrange sections by clicking &quot;Move To...&quot;,
              or delete sections by clicking &quot;Delete&quot; in the popup menu.</p>
    </div>
  </div>
</li>\n",
        show_me("sections_list_hover"),
        show_me("pages_list_hover"),
        show_me("sections_list_hover"),
        show_me("pages_list_hover"),
    );
    if !owner_view {
        s += &format!(
            "<li class=\"option edit_step\">
  <a href=\"#\" class=\"header\">Page Content</a>
  <div class=\"details\" style=\"display: none;\">
    The content you see on a page is the same content any visitors
              will see. To edit this content, click the &quot;{EDIT_LINK_TEXT}&quot;
              link ({}) and the page will change to editing mode.
  </div>
</li>
<li class=\"option editing_mode\" style=\"display: none;\">
  <a href=\"#\" class=\"header\">Page Content</a>
  <div class=\"details\" style=\"display: none;\">
    <div style=\"font-size: 0.8em;\">
      <p>Now you&#39;re editing! Rename the page or change commenting
                options ({}) if you like. You can save, preview or
                cancel your changes at any time by clicking the button on the
                right side ({}).</p>
      <p>Content is divided into subsections, which each have a dotted
                border. You can delete or edit the contents of a subsection by
                clicking the <i class=\"icon-edit\"></i> or <img alt=\"Delete\" src=\"{delete_png}\" /> icons at the top
                right corner of the subsection.</p>
      <p>To add new subsections, find and click the type of content you
                want to add in the options list on the right side of the page
                ({}).</p>
    </div>
  </div>
</li>\n",
            show_me("edit_content_hover"),
            show_me("page_settings_hover"),
            show_me("page_buttons_hover"),
            show_me("page_add_subsection_hover"),
        );
    } else {
        s += &format!(
            "<li class=\"option add_step adding_submissions\">
  <a href=\"#\" class=\"header icon-add\">Adding Submissions</a>
  <div class=\"details\" style=\"display: none;\">
    You may have noticed at the bottom of this page is a list of
              recent submissions from your classes ({}). You can quickly
              add submissions to new pages in your portfolio from this page.
              Just click the submission you want to add and a simple dialog
              will pop up.
  </div>
</li>
<li class=\"option adding_submissions_dialog\" style=\"display: none;\">
  <a href=\"#\" class=\"header icon-add\">Adding Submissions</a>
  <div class=\"details\" style=\"display: none;\">
    Great! Now to finish adding the submission, you need to choose
              which section you&#39;d like to add it to and give the page a name.
              After you click &quot;Add Page&quot; you&#39;ll be taken to the new page so you
              can edit it in more detail if you like.
  </div>
</li>\n",
            show_me("recent_submissions_hover"),
        );
    }
    s += &format!(
        "<li class=\"option edit_step\">
  <a href=\"#\" class=\"header icon-settings\">ePortfolio Settings</a>
  <div class=\"details\" style=\"display: none;\">
    To change the settings for your ePortfolio, click the &quot;ePortfolio
            Settings&quot; link ({}). You can rename the portfolio and also
            change whether it is public or private. Private portfolios are only
            visible to those to whom you grant access.
  </div>
</li>\n",
        show_me("eportfolio_settings_hover")
    );
    if owner_view {
        s += &format!(
            "<li class=\"option publish_step\">
  <a href=\"#\" class=\"header icon-arrow-right\">Let&#39;s Do It</a>
  <div class=\"details\" style=\"display: none;\">
    Ready to get started? You can always get back to this wizard from
              any page by clicking the &quot;{HELP_LINK_TEXT}&quot; link you&#39;ll
              see there.
    <div style=\"text-align: center; font-size: 1.2em;\">
      <b><a href=\"/eportfolios/{ep_id}?view=preview\">View the Portfolio</a></b>
    </div>
  </div>
</li>\n"
        );
    }
    s + "</ul>
</div>
<div class=\"wizard_details\">
  <div>
    <h3 class=\"header\" style=\"display: none;\">Step</h3>
    <div style=\"text-align: center; font-size: 1.5em; margin-top: 5px;\">
      <a class=\"link\">&nbsp;</a>
    </div>
  </div>
</div>
<div class=\"clear\"></div>\n"
}

/// One of `EportfolioEntry#content_sections`.
enum Section {
    /// A bare string (`Array(content)` of a String).
    Text(String),
    /// A `rich_text` or `html` hash section, its content already `Sanitize.clean`ed.
    Rich(RichSection),
}

struct RichSection {
    stype: String,
    type_name: &'static str,
    body: String,
    /// A submission section's `submission_id` as stored and as an id.
    submission: Option<(String, i64)>,
}

/// Ruby's `String#inspect` for the characters Rust renders; `None` otherwise.
fn ruby_inspect_str(s: &str) -> Option<String> {
    let mut out = String::from("\"");
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if c.is_control() => return None,
            c => out.push(c),
        }
    }
    out.push('"');
    Some(out)
}

/// `content_sections` and the textarea's `content.to_s` (Ruby 3.4 `inspect`).
fn parse_sections(raw: Option<&str>) -> Result<(Vec<Section>, String), Fallback> {
    use yaml_rust2::{Yaml, YamlLoader};
    let Some(raw) = raw else { return Ok((vec![], String::new())) };
    if !raw.starts_with("---") {
        return Ok((vec![Section::Text(raw.to_string())], raw.to_string()));
    }
    let docs = YamlLoader::load_from_str(raw).map_err(|_| Fallback("unparseable content YAML"))?;
    match docs.into_iter().next() {
        None | Some(Yaml::Null) => Ok((vec![], String::new())),
        Some(Yaml::String(t)) => Ok((vec![Section::Text(t.clone())], t)),
        Some(Yaml::Array(items)) => {
            let mut sections = Vec::with_capacity(items.len());
            let mut inspected = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Yaml::String(t) => {
                        inspected.push(ruby_inspect_str(&t).ok_or(Fallback("eportfolio page section HTML"))?);
                        sections.push(Section::Text(t));
                    }
                    Yaml::Hash(map) => {
                        let mut fields: Vec<(String, Option<String>)> = Vec::new();
                        let mut parts = Vec::new();
                        for (k, v) in map {
                            let Yaml::String(k) = k else { return Err(Fallback("eportfolio page section HTML")) };
                            let (name, sym) = match k.strip_prefix(':') {
                                Some(n) => (n.to_string(), true),
                                None => (k.clone(), false),
                            };
                            let (val, shown) = match &v {
                                Yaml::String(t) => {
                                    (Some(t.clone()), ruby_inspect_str(t).ok_or(Fallback("eportfolio page section HTML"))?)
                                }
                                // `parse_content` stores `submission_id.to_i`
                                Yaml::Integer(i) => (Some(i.to_string()), i.to_string()),
                                Yaml::Null => (None, "nil".to_string()),
                                _ => return Err(Fallback("eportfolio page section HTML")),
                            };
                            if sym {
                                if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                                    return Err(Fallback("eportfolio page section HTML"));
                                }
                                parts.push(format!("{name}: {shown}"));
                            } else {
                                parts.push(format!("{} => {shown}", ruby_inspect_str(&name).ok_or(Fallback("eportfolio page section HTML"))?));
                            }
                            fields.push((name, val));
                        }
                        inspected.push(format!("{{{}}}", parts.join(", ")));
                        let get = |k: &str| fields.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.clone());
                        if get("attachment_id").is_some() {
                            return Err(Fallback("eportfolio page section HTML"));
                        }
                        let stype = get("section_type");
                        if let Some(sub) = get("submission_id") {
                            if stype.as_deref() != Some("submission") {
                                return Err(Fallback("eportfolio page section HTML"));
                            }
                            let id = sub.parse::<i64>().map_err(|_| Fallback("eportfolio page section HTML"))?;
                            sections.push(Section::Rich(RichSection {
                                stype: "submission".into(),
                                type_name: "Course Submission",
                                body: String::new(),
                                submission: Some((sub, id)),
                            }));
                            continue;
                        }
                        let type_name = match stype.as_deref() {
                            // `page_section["section_type"] == "rich_text"`; a hash without one names nothing
                            None => "",
                            Some("rich_text") => "Rich Text Content",
                            Some("html") => "HTML/Embedded Content",
                            _ => return Err(Fallback("eportfolio page section HTML")),
                        };
                        let body = match get("content") {
                            Some(c) => canvas_a11y::sanitize::clean_canvas(&c).map_err(|_| Fallback("eportfolio page section HTML"))?,
                            None => "Nothing Entered Yet".to_string(),
                        };
                        sections.push(Section::Rich(RichSection {
                            stype: stype.unwrap_or_else(|| "rich_text".into()),
                            type_name,
                            body,
                            submission: None,
                        }));
                    }
                    _ => return Err(Fallback("eportfolio page section HTML")),
                }
            }
            Ok((sections, format!("[{}]", inspected.join(", "))))
        }
        _ => Err(Fallback("eportfolio page content shape")),
    }
}
