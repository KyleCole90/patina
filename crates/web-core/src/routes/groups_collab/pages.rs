//! The part of `routes::groups_collab::pages` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/pages.rs.

use std::collections::HashMap;
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store as gdb;
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_serializers::{Rows, ProjectionError};
use crate::api::Fallback;
use crate::page::nav::esc;
use crate::page;
use crate::page::{AccountShell, Crumb, GroupShell, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

/// `GET /groups/:group_id/users` (`ContextController#roster` for `Group`).
/// With the request headers, a refused viewer gets the 401 page.
pub async fn group_roster_page_with_headers(
    mut req: Req,
    raw_group: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    if req.ctx.login.is_none() {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::redirect_to_login(&req, cookie);
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `require_context`: `api_find(Group.active, params[:group_id])`
    let gid = crate::api::find::group_id(&req.ctx, &raw_group).await?.ok_or(Fallback::NOT_FOUND)?;
    let extra = &["read_roster", "manage_students"];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    if !ctx.can("read_roster") {
        let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
        return render_unauthorized_page(&req, &shell, &headers, Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })), public.as_deref(), None, false)
            .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let course_filter = if ctx.can("read_as_admin") {
        None
    } else {
        ctx.parent_course.as_ref().map(|c| c.id)
    };
    let members = gdb::group_roster_members(pool, gid, course_filter).await?;
    let instructors = if let Some(pc) = &ctx.parent_course {
        // `UserSearch.scope_for(course, @current_user)` intersects the
        // instructor list with users visible through any current enrollment.
        let vis = canvas_db::courses_rows::course_section_visibilities(pool, pc.id, me).await?;
        let sections: Vec<_> = vis.iter().map(|v| v.0).collect();
        let limited = !vis.is_empty() && vis.iter().all(|v| v.1);
        let env = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let (roster, admin) = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&env, |features| {
                let p = Policy::new(&ctx.facts, features, now);
                let course = &ctx.facts.courses[&canvas_policy::ids::CourseId(pc.id)];
                let can = |r| p.grants(course, Some(canvas_policy::ids::UserId(me)), r);
                let admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
                    .into_iter().any(can);
                (can("read_roster"), admin)
            })
            .await?;
        let mut instructors = gdb::course_participating_instructors(
            pool, pc.id, (limited && (roster || admin)).then_some(sections.as_slice()), admin,
        ).await?;
        if !roster && !admin {
            instructors.retain(|u| u.id == me || vis.iter().any(|v| v.2 == Some(u.id)));
        }
        instructors
    } else {
        vec![]
    };

    let avatars = if shell.avatars_enabled {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(),
            origin: req.base_url(),
        };
        let users: Vec<_> = members.iter().chain(&instructors).map(|u| u.id).collect();
        let need = canvas_serializers::Need { users, ..Default::default() };
        let rows = Rows::load(pool, &need, shell.root.id).await?;
        let mut perm = super::Perm::load(&call, &rows.policy_scope(Some(me), shell.root.id)).await?;
        perm.ask(|p| {
            let v = super::view(&call, p, &rows);
            need.users.iter().map(|&id| Ok((id, v.avatar_url(v.user(id))?.unwrap_or_default())))
                .collect::<Result<HashMap<_, _>, ProjectionError>>()
        }).await??
    } else {
        HashMap::new()
    };
    let avatar = |id: i64, short: &str, context: &str| {
        avatars.get(&id).map(|url| format!(
            r#"<a class="fs-exclude avatar " style="background-image: url({});width: 30px;height: 30px" href="{context}/users/{id}"><span class="screenreader-only">{}</span></a>"#,
            esc(url), esc(short)
        )).unwrap_or_default()
    };

    let mem_type = ctx.has_membership_row.then_some("GroupMembership");
    let _ = gdb::log_asset_access(
        pool,
        me,
        "Group",
        gid,
        ctx.group.root_account_id,
        &format!("roster:group_{gid}"),
        "roster",
        "other",
        None,
        mem_type,
        now,
    )
    .await;

    let l = shell.locale.as_str();
    let is_teacher = ctx.can("manage_students");
    let gname = ctx.group.name.clone().unwrap_or_default();
    let people_lbl = crate::i18n::t_inferred(l, "People", &[]);
    let people_esc = esc(&people_lbl);
    let view_services = esc(&crate::i18n::t(
        l,
        "context.roster_right_side.links.view_services",
        "View Registered Services",
        &[],
    ));
    let grp_members = esc(&crate::i18n::t(
        l,
        "context.roster.group_members",
        "Group Members",
        &[],
    ));
    let teachers_tas = esc(&crate::i18n::t(
        l,
        "context.roster.teachers_and_tas",
        "Teachers & TAs",
        &[],
    ));

    let mut content = String::with_capacity(2048);
    content.push_str(&format!(
        "<div class=\"ic-Action-header\">\n\
           <div class=\"ic-Action-header__Primary\">\n\
             <h1 class=\"screenreader-only\">{people_esc}</h1>\n\
           </div>\n\
           <div class=\"ic-Action-header__Secondary\">\n\
             <div id=\"people-options\" class=\"al-dropdown__container\" style=\"position: relative;\">\n\
               <button type=\"button\" class=\"al-trigger Button\">\n\
                 <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
                 <span class=\"screenreader-only\">More Options</span>\n\
               </button>\n\
               <ul class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\">\n\
                 <li role=\"presentation\">\n\
                   <a href=\"/groups/{gid}/user_services\"><i class=\"icon-link\"></i>{view_services}</a>\n\
                 </li>\n\
               </ul>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div class=\"roster-container\">\n\
           <div class=\"roster roster-column student_roster\">\n\
             <h2>{grp_members}</h2>\n\
             <ul class=\"user-list\">\n"
    ));

    for u in &members {
        let name = u.name.as_deref().unwrap_or("");
        let short = u.short_name.as_deref().unwrap_or(name);
        let display = if is_teacher { name } else { short };
        content.push_str(&format!(
            "      <li class=\"user-list__item\" id=\"user_{}\">\n\
               {}\n<div class=\"user-list__item-details\">\n\
                 <a href=\"/groups/{gid}/users/{}\" class=\"user_name\" >\n\
                   {}",
            u.id,
            avatar(u.id, short, &format!("/groups/{gid}")),
            u.id,
            esc(display),
        ));
        if let Some(p) = u.pronouns.as_deref().filter(|s| !s.is_empty()) {
            content.push_str(&format!("\n          <i>({})</i>", esc(p)));
        }
        content.push_str("\n        </a>\n");
        if is_teacher {
            content.push_str(&format!(
                "        <div class=\"short_name\">{}</div>\n\
                 <div class=\"email\">{}</div>\n",
                esc(short),
                esc(u.email.as_deref().unwrap_or("")),
            ));
        }
        content.push_str("      </div>\n    </li>\n");
    }
    content.push_str("    </ul>\n  </div>\n");

    if let Some(pc) = &ctx.parent_course {
        content.push_str(&format!(
            "  <div class=\"roster roster-column teacher_roster\">\n\
               <h2>{teachers_tas}</h2>\n\
               <ul class=\"user-list\">\n"
        ));
        for t in &instructors {
            let name = t.name.as_deref().unwrap_or("");
            let short = t.short_name.as_deref().unwrap_or(name);
            content.push_str(&format!(
                "      <li class=\"user-list__item\" id=\"user_{}\">\n\
                   {}\n<div class=\"user-list__item-details\">\n\
                     <a href=\"/courses/{}/users/{}\" class=\"user_name\" >\n\
                       {}",
                t.id,
                avatar(t.id, short, &format!("/courses/{}", pc.id)),
                pc.id,
                t.id,
                esc(name),
            ));
            if let Some(p) = t.pronouns.as_deref().filter(|s| !s.is_empty()) {
                content.push_str(&format!("\n          <i>({})</i>", esc(p)));
            }
            content.push_str("\n        </a>\n");
            if is_teacher {
                content.push_str(&format!(
                    "        <div class=\"short_name\">{}</div>\n\
                     <div class=\"email\">{}</div>\n",
                    esc(short),
                    esc(t.email.as_deref().unwrap_or("")),
                ));
            }
            content.push_str("      </div>\n    </li>\n");
        }
        content.push_str("    </ul>\n  </div>\n");
    }
    content.push_str("</div>\n");

    let grp_roster = crate::i18n::t_inferred(l, "Group Roster", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&grp_roster, &gname])),
        js_bundles: vec!["context_roster_groups"],
        css_bundles: vec!["roster", "addpeople"],
        crumbs: vec![Crumb::link(people_lbl, format!("/groups/{gid}/users"))],
        active_tab: Some("people".into()),
        instui_topnav: true,
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `ApplicationController#render_unauthorized_action` (`shared/unauthorized.html.erb`) for a
/// logged-in HTML request on a group: the context page with no left side and no crumbs.
/// `wrap` is the shell's `page` (e.g. `GroupShell::page`); `public_name` is set when
/// `@context.is_public`.
pub async fn render_unauthorized_page(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, wrap, public_name, active_tab, instui_topnav, true).await
}

/// [`render_unauthorized_page`] with `@unauthorized_message` set, under the
/// "Not Yet Available" heading when `@unauthorized_reason` is `:unpublished`.
pub async fn render_unauthorized_page_message(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    message: &str,
    unpublished: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, wrap, None, None, false, true, Some(message), unpublished).await
}

/// [`render_unauthorized_page`] with no `@context` (the dashboard): no
/// message paragraph, and nothing set `@js_env`.
pub async fn render_unauthorized_no_context(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, Box::new(|p| p), None, None, false, false).await
}

/// [`render_unauthorized_no_context`] for a controller that set `active_tab`
/// (`files#show` for a quiz submission's file).
pub async fn render_unauthorized_no_context_in_tab(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, Box::new(|p| p), None, active_tab, false, false).await
}

/// [`render_unauthorized_no_context`] with a custom `wrap` closure (e.g.
/// eportfolio pages that set RCE `env` and `legacy_math` without a `@context`).
pub async fn render_unauthorized_no_context_wrap(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
) -> Result<Response, Fallback> {
    unauthorized_page_inner(req, shell, headers, wrap, None, None, false, false).await
}

/// [`render_unauthorized_no_context`] with `@unauthorized_message` set
/// (`reject_student_view_student`'s message, say).
pub async fn render_unauthorized_message(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    message: &str,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, Box::new(|p| p), None, None, false, false, Some(message), false).await
}

/// `reject_student_view_student` after `require_context`: the 401 page in
/// the context `wrap` draws, with the Student View message.
pub async fn reject_student_view_in(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        shell.locale.as_str(),
        "application.errors.student_view_unauthorized",
        "You cannot access this functionality in student view.",
        &[],
    );
    // nothing called `js_env` before the before_action: no head consent script
    let wrap = Box::new(move |p: Page| Page { js_env_from_view: true, ..wrap(p) });
    let mut res = unauthorized_page_body(req, shell, headers, wrap, None, active_tab, false, true, Some(&msg), false).await?;
    // a before_action renders before `cache_buster`: `no-cache`, no Pragma
    let h = res.headers_mut();
    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    h.remove(axum::http::header::PRAGMA);
    Ok(res)
}

/// The unauthorized page when `@context` is the current user (the implicit
/// context of bare `/files/:id` routes, on the files tab).
pub async fn render_unauthorized_user_context(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    me: i64,
) -> Result<Response, Fallback> {
    render_unauthorized_in_user(req, shell, headers, me, shell.user.short_name(), Some("files")).await
}

/// The unauthorized page when `@context` is user `uid` (named
/// `short_name`); `ENV.current_context` only names the viewer.
pub async fn render_unauthorized_in_user(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    uid: i64,
    short_name: &str,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    render_unauthorized_in_user_with_math(req, shell, headers, uid, (uid == shell.user.id).then_some(short_name), active_tab, false).await
}

pub async fn render_unauthorized_in_user_with_math(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    uid: i64,
    context_name: Option<&str>,
    active_tab: Option<&'static str>,
    legacy_math: bool,
) -> Result<Response, Fallback> {
    let current_context = context_name.map(|name| {
        serde_json::json!({
            "id": uid.to_string(),
            "name": name,
            "type": "User",
            // `ApplicationController#user_url`: the profile URL only for
            // the current user
            "url": if uid == shell.user.id {
                format!("{}://{}/about/{uid}", req.scheme, req.host)
            } else {
                format!("{}://{}/users/{uid}", req.scheme, req.host)
            },
        })
    });
    // `CONTEXT_TIMEZONE`: `@context.time_zone`, when the user set one
    let pool = req.ctx.app.db.default_pool();
    let zone = canvas_db::users::profile(pool, uid)
        .await?
        .and_then(|u| u.time_zone)
        .as_deref()
        .and_then(crate::time_parse::known_zone);
    if let Some(z) = &zone {
        crate::page::layout::preflight_zone(&z.iana)?;
    }
    let wrap = Box::new(move |mut p: Page| {
        if let Some(z) = zone {
            p.env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(z.iana));
        }
        p.legacy_math |= legacy_math;
        p.user_current_context = current_context;
        p.context_features = Some([false, false]);
        p.context_asset = Some(format!("user_{uid}"));
        // the message shows, yet the js_env still comes from the view
        p.js_env_from_view = true;
        p
    });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

/// The unauthorized page when `@context` is an account.
pub async fn render_unauthorized_in_account(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account_id: i64,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let account = AccountShell::load_or_site_admin(req, shell, account_id, &[]).await?;
    let wrap = Box::new(move |p: Page| Page { js_env_from_view: true, ..account.page(p) });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

/// [`render_unauthorized_in_account`] after the action (or a `before_action`)
/// called `js_env`: the 401 page carries `env`.
pub async fn render_unauthorized_in_account_env(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    account: AccountShell,
    env: serde_json::Map<String, serde_json::Value>,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    let wrap = Box::new(move |p: Page| {
        let mut p = account.page(p);
        p.env.extend(env);
        p
    });
    unauthorized_page_inner(req, shell, headers, wrap, None, active_tab, false, true).await
}

#[allow(clippy::too_many_arguments)]
pub async fn unauthorized_page_inner(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    with_context: bool,
) -> Result<Response, Fallback> {
    unauthorized_page_body(req, shell, headers, wrap, public_name, active_tab, instui_topnav, with_context, None, false).await
}

/// `ms_office?`: `user_agent.include?("ms-office") || user_agent.match?(%r{Word/\d+\.\d+})`
pub fn is_ms_office(ua: &str) -> bool {
    ua.contains("ms-office")
        || ua.match_indices("Word/").any(|(i, m)| {
            let rest = &ua[i + m.len()..];
            let major = rest.bytes().take_while(u8::is_ascii_digit).count();
            major > 0 && rest[major..].strip_prefix('.').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        })
}

#[allow(clippy::too_many_arguments)]
pub async fn unauthorized_page_body(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    wrap: Box<dyn FnOnce(Page) -> Page + Send + '_>,
    public_name: Option<&str>,
    active_tab: Option<&'static str>,
    instui_topnav: bool,
    with_context: bool,
    unauthorized_message: Option<&str>,
    unpublished: bool,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    use axum::http::{StatusCode, header};
    // `fix_ms_office_redirects`: `render plain: ""`, returning before `set_no_cache_headers`
    if req.user_agent.as_deref().is_some_and(is_ms_office) {
        // `formats: :html` keeps the HTML content type; `cache_buster` still runs
        let res = (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], "").into_response();
        return Ok(crate::routes::auth::login_redirect::cache_buster(crate::page::error_pages::is_xhr(headers), res));
    }
    let link = if with_context && unauthorized_message.is_none() {
        crate::page::broken_links::prepare(req, shell, headers, true).await
    } else { None };
    let banner = crate::page::broken_links::banner(&link, &shell.locale);
    let key = &req.ctx.app.cookie_key;
    let l = shell.locale.as_str();
    let access_denied = esc(&crate::i18n::t_inferred(l, "Access Denied", &[]));
    let (img, heading) = if unpublished {
        let heading = esc(&crate::i18n::t(l, "shared.unauthorized.headings.unpublished", "Not Yet Available", &[]));
        ("401_unpublished", format!("      <h1>{heading}</h1>"))
    } else if req.params.has("embedded") {
        ("401_permissions", format!("        <h3>{access_denied}</h3>"))
    } else {
        ("401_permissions", format!("        <h1>{access_denied}</h1>"))
    };
    let pub_line = public_name.map_or(String::new(), |n| {
        let name = esc(n);
        let line = crate::i18n::t_wrapped(
            l,
            "shared.unauthorized.public_course",
            "This page is part of the content for the course, **%{course}**.",
            &[("course", &name)],
            &["<em>\\1</em>", "<strong>\\1</strong>"],
        );
        format!("          {line}\n")
    });
    let message = if let Some(m) = unauthorized_message {
        format!("\n      <p>{}</p>", esc(m))
    } else if with_context {
        let no_access = esc(&crate::i18n::t_inferred(
            l,
            "You don't have access to view this resource.",
            &[],
        ));
        format!("\n      <p>\n{pub_line}        {no_access}\n      </p>")
    } else {
        String::new()
    };
    let content = format!(
        "\n<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/{img}.svg\">\n{heading}{message}\n{banner}</div>\n"
    );

    // `store_location`; rendering sweeps the incoming flash
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    use crate::routes::auth::session_cookie::{clean_return_to, SessionVal};
    match clean_return_to(&req.fullpath, &req.base_url()) {
        Some(url) => sess.set_str("return_to", &url),
        None => sess.set("return_to", SessionVal::Nil),
    }

    let mut body_classes = Vec::with_capacity(2);
    if req.params.has("embedded") {
        body_classes.push("embedded");
    }
    body_classes.push("full-width");
    let unauth_title = crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]);
    let mut page = wrap(Page {
        title: Some(format!("  {unauth_title}\n")),
        body_classes,
        active_tab: active_tab.map(Into::into),
        context_in_env: true,
        instui_topnav,
        content,
        js_env_from_view: !with_context,
        ..Page::default()
    });
    page.tabs = None;
    if !page.instui_topnav || !shell.flag(Owner::Root, "instui_nav") {
        page.crumbs.clear();
        page.crumb_ids.clear();
    }
    // the incoming flash is swept; a key the action set to nil
    // (`flash[:notice] = nil`) is this request's, so it stays, as nil
    if page.flash_cleared.is_empty() {
        sess.delete("flash");
    } else {
        use crate::routes::auth::session_cookie::{SessionVal, marshal_hash};
        let flashes = page.flash_cleared.iter().map(|k| (SessionVal::str_utf8(k), SessionVal::Nil)).collect();
        sess.set(
            "flash",
            marshal_hash(vec![("discard", SessionVal::Array(Vec::new())), ("flashes", SessionVal::Hash(flashes, None))]),
        );
    }
    let set_cookie = sess.to_set_cookie(key, now);
    let mut res = page::render(req, shell, page).await?;
    crate::page::broken_links::defer(req, &mut res, link);
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    res.headers_mut().append(header::SET_COOKIE, set_cookie);
    res.extensions_mut().insert(page::FlashSwept);
    Ok(res)
}

/// The context `shared/_dashboard_messages` lists conference notices for,
/// with the context rights `WebConference`'s policy reads.
pub struct NoticeContext {
    pub context_type: &'static str,
    pub id: i64,
    pub can_read: bool,
    pub create: bool,
    pub delete: bool,
}

/// `shared/_dashboard_messages`' `users/_current_conference` notices: the
/// context's conferences that list the viewer and are `active?`. A course
/// (`courses#show`) asks `active?(allow_check: false)`; a group
/// (`groups#show`) asks `active?` of every one of its conferences, which
/// calls the plugin's API for any whose dates don't settle it (left to
/// Rails). The plugins register a `scheduled_date` user setting, but
/// none overrides `WebConference#scheduled_date`, which returns nil.
pub async fn conference_notices_html(req: &Req, shell: &Shell, at: &NoticeContext) -> Result<String, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    // `WebConference.active`: every registered web conferencing plugin
    let types: Vec<String> = ["Wimba", "BigBlueButton", "AdobeConnect", "Dimdim"].map(String::from).to_vec();
    let group = at.context_type == "Group";
    let mut active = std::collections::HashSet::new();
    if group {
        for c in gdb::list_context_conferences(pool, "Group", at.id, &types, None).await? {
            if super::conf_extra::active_for_policy(&req.ctx, &c).await? {
                active.insert(c.id);
            }
        }
    }
    // a course lists its conferences newest first; a group's have no order
    let mut mine = gdb::list_context_conferences(pool, at.context_type, at.id, &types, Some(me)).await?;
    if group {
        mine.sort_by_key(|c| c.id);
    }
    let current: Vec<_> = mine.iter().filter(|c| {
        if group {
            active.contains(&c.id)
        } else {
            super::conf_extra::active_by_dates(now, c.start_at, c.end_at, c.ended_at) == Some(true)
        }
    }).collect();
    // `can :join`: a listed user who can read the context
    if current.is_empty() || !at.can_read {
        return Ok(String::new());
    }
    let l = shell.locale.as_str();
    let zone = shell.zone()?;
    let ids: Vec<i64> = current.iter().map(|c| c.id).collect();
    let parts = gdb::list_conference_participants(pool, &ids).await?;
    let prefix = if group { format!("/groups/{}", at.id) } else { format!("/courses/{}", at.id) };
    let inv_lbl = esc(&crate::i18n::t(l, "global_message_icons.invitation", "invitation", &[]));
    let close_lbl = esc(&crate::i18n::t(l, "conferences.show.buttons.close", "End it now", &[]));
    let join_lbl = esc(&crate::i18n::t(l, "conferences.show.buttons.join", "Join it now", &[]));
    let mut out = String::new();
    for c in current {
        let raw_title = c.title.as_deref().unwrap_or("");
        let started_str = match c.started_at {
            Some(started) => {
                crate::i18n::time_string(l, zone.utc_to_local(started))
            }
            None => String::new(),
        };
        let attendees = parts
            .iter()
            .filter(|p| p.web_conference_id == c.id && p.participation_type.as_deref() == Some("attendee"))
            .count();
        let count_str = crate::i18n::t_count(
            l,
            "users.current_conference.participant_count",
            "1 participant",
            "%{count} participants",
            attendees as i64,
            &[],
        );
        let url = format!("{prefix}/conferences/{}", c.id);
        // TextHelper#mt escapes interpolations before translating, then
        // HTML-escapes the whole Markdown string. A trailing backslash
        // can change how Redcarpet parses the link's closing bracket.
        let literal = |value: &str| {
            let mut out = String::new();
            for c in value.split_ascii_whitespace().collect::<Vec<_>>().join(" ").chars() {
                if r"\`*_{}[]()#+-.!".contains(c) {
                    out.push('\\');
                }
                if c == '*' {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        };
        let text = crate::i18n::t(
            l,
            "users.current_conference.current_conference_text",
            "You have been invited to join **[%{conference}](%{link_to_conference})**. It started at %{started_at} and has %{participant_count}.",
            &[
                ("conference", &literal(raw_title)),
                ("link_to_conference", &literal(&url)),
                ("started_at", &literal(&started_str)),
                ("participant_count", &literal(&count_str)),
            ],
        );
        let rendered = redcarpet::render_html(&esc(&text), "");
        let msg = rendered.trim();
        let msg = msg.strip_prefix("<p>").and_then(|s| s.strip_suffix("</p>")).unwrap_or(msg);
        // `can :close`: the initiator, or anyone who may delete, with `create_conferences`
        let close = if at.create && (c.user_id == me || at.delete) {
            format!(
                "        <a href=\"{url}/close\" class=\"btn btn-small close_conference_link\">\n          {close_lbl}\n        </a>\n"
            )
        } else {
            String::new()
        };
        out.push_str(&format!(
            "<div class=\"ic-notification conference\">\n  <div class=\"ic-notification__icon\" role=\"presentation\">\n    <i class=\"icon-invitation\"></i>\n    <span class=\"screenreader-only\">\n      {inv_lbl}\n    </span>\n  </div>\n  <div class=\"ic-notification__content\">\n    <div class=\"ic-notification__message notification_message\">\n      {msg}\n    </div>\n    <div class=\"ic-notification__actions\">\n{close}      <a target=\"_blank\" href=\"{url}/join\" class=\"Button Button--small Button--primary join_conference_link\">\n        {join_lbl}\n      </a>\n    </div>\n  </div>\n</div>\n"
        ));
    }
    Ok(out)
}
