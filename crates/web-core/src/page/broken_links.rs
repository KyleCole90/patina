//! BrokenLinkHelper#send_broken_content! is best effort. Check the
//! referring asset and its recipients before rendering the banner, then
//! deliver after the layout succeeds so a rescue cannot send twice.
use axum::http::{HeaderMap, header};
use canvas_db::{broken_links as db, notify_store as store};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::wiki_page::{WikiScope, load_wiki};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use crate::{notifications, redirect::html_escape as esc};
use super::{Req, Shell};

pub struct Broken {
    asset: db::LinkAsset,
    kind: &'static str,
    recipients: Vec<i64>,
    location: String,
    anchor: String,
    context: i64,
    inaccessible: bool,
}

fn target(path: &str) -> Option<(bool, i64, &'static str, String)> {
    let (controller, action) = crate::route_actions::find("GET", path)?;
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    let mut parts = path.trim_start_matches('/').split('/');
    let group = match parts.next()? { "groups" => true, "courses" => false, _ => return None };
    let id = parts.next()?.parse().ok()?;
    let kind = match controller {
        "courses" if action == "show" => return Some((false, id, "WikiPage", String::new())),
        "wiki_pages" => "WikiPage",
        "assignments" => "Assignment",
        "quizzes/quizzes" | "quizzes" => "Quizzes::Quiz",
        "discussion_topics" => "DiscussionTopic",
        _ => return None,
    };
    parts.next()?;
    let key = parts.next()?;
    let key = crate::api::Params::from_query(&format!("id={key}")).get("id")?.to_owned();
    Some((group, id, kind, key))
}

pub async fn prepare(req: &Req, shell: &Shell, headers: &HeaderMap, inaccessible: bool) -> Option<Broken> {
    if shell.anonymous { return None; }
    let location = headers.get(header::REFERER)?.to_str().ok()?;
    let uri = location.parse::<axum::http::Uri>().ok()?;
    let (group, id, kind, key) = target(uri.path())?;
    let pool = req.ctx.app.db.default_pool();
    let asset = db::asset(pool, group, id, kind, &key).await.ok()??;
    let anchor = canvas_a11y::user_content::anchor_text_ending_in(&asset.body, &req.fullpath).ok()?;
    if anchor.trim().is_empty() { return None; }
    let users = if group {
        db::group_participants(pool, id).await.ok()?
    } else {
        store::course_participating_admin_ids(pool, id).await.ok()?
    };
    let scope = WikiScope {
        users: users.iter().copied().map(UserId).collect(),
        accounts: vec![AccountId(asset.root_id), AccountId(shell.site_admin)],
        courses: if group { vec![] } else { vec![CourseId(id)] },
        groups: if group { vec![id] } else { vec![] },
        wiki_pages: if kind == "WikiPage" { vec![asset.id] } else { vec![] },
        ..Default::default()
    };
    let mut facts = load_wiki(pool, &scope).await.ok()?;
    if matches!(kind, "Assignment" | "DiscussionTopic") {
        let mut cw = CourseworkScope::default();
        if kind == "Assignment" { cw.assignments.push(asset.id); } else { cw.discussion_topics.push(asset.id); }
        coursework_facts::load(pool, &mut facts, &cw).await.ok()?;
    }
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let recipients = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags).settle(&env, |flags| {
        let p = canvas_policy::Policy::new(&facts, flags, req.ctx.clock.now_naive());
        users.iter().copied().filter(|&uid| {
            let user = UserId(uid);
            if !group && !facts.enrollments.iter().any(|e| e.user == user && e.course == CourseId(id) && e.kind.admin() && e.active_by_date()) {
                return false;
            }
            let u = Some(user);
            match kind {
                "Assignment" => facts.coursework.assignments.get(&asset.id).is_some_and(|a| p.grants(a, u, "update")),
                "DiscussionTopic" => facts.coursework.discussion_topics.get(&asset.id).is_some_and(|t| p.grants(t, u, "update")),
                "WikiPage" => facts.wiki.wiki_pages.get(&asset.id).is_some_and(|w| p.grants(w, u, "update") || p.grants(w, u, "update_content")),
                "Quizzes::Quiz" => facts.courses.get(&CourseId(id)).is_some_and(|c| p.grants(c, u, "manage_assignments_edit")),
                _ => false,
            }
        }).collect::<Vec<_>>()
    }).await.ok()?;
    if recipients.is_empty() || recipients.contains(&shell.user.id) { return None; }
    Some(Broken { asset, kind, recipients, context: id, location: location.to_owned(), anchor, inaccessible })
}

pub fn banner(link: &Option<Broken>, locale: &str) -> String {
    if link.is_none() { return String::new(); }
    let notice = crate::i18n::t_inferred(locale, "We've let your instructor know to review this link as soon as possible.", &[]);
    format!("    <p>{}</p>\n", esc(&notice))
}

// An error renderer can return a response to a caller that still has
// fallible work. Deliver only for the response selected by dispatch.
struct Pending {
    link: Broken,
    base: String,
    url: String,
    path: String,
    now: chrono::NaiveDateTime,
}

pub fn defer(req: &Req, res: &mut axum::response::Response, link: Option<Broken>) {
    let Some(link) = link else { return };
    res.extensions_mut().insert(std::sync::Arc::new(Pending {
        link,
        base: notifications::base_url(&req.ctx),
        url: format!("{}{}", req.base_url(), req.fullpath),
        path: req.path.clone(),
        now: req.ctx.clock.now_naive(),
    }));
}

pub async fn deliver(pool: &canvas_db::PgPool, res: &mut axum::response::Response) {
    let Some(pending) = res.extensions_mut().remove::<std::sync::Arc<Pending>>() else { return };
    let Pending { link: b, base, url, path, now } = pending.as_ref();
    let a = &b.asset;
    let Ok(Some((n, plan))) = notifications::plan_context(pool, "Content Link Error", &b.recipients, a.root_id, &[b.context]).await else { return };
    let mut msg = if b.inaccessible {
        "In %{asset_link}, students are clicking %{bad_link} to content they cannot access."
    } else {
        "In %{asset_link}, students are clicking %{bad_link} to a non-existent page in your course."
    };
    if let Some((group, id, kind, key)) = target(path) {
        if !group && id != b.context {
            msg = "In %{asset_link}, students are clicking %{bad_link} to content in a different course.";
        } else if let Ok(Some(dest)) = db::asset(pool, group, id, kind, &key).await {
            match dest.state.as_str() {
                "deleted" => msg = "Students are clicking on %{bad_link} to content that has been removed in %{asset_link}.",
                "unpublished" | "created" => msg = "Students are attempting to access unpublished content, %{bad_link}, in %{asset_link}.",
                _ => {}
            }
        }
    }
    let validator = format!("{base}/courses/{}/link_validator", b.context);
    let display = |link: &str, bad: &str| crate::i18n::t_inferred("en", msg, &[("asset_link", link), ("bad_link", bad)]);
    let text = display(&b.location, &format!("\"{}\" ({url})", b.anchor));
    let html = display(&format!("<a href='{}'>{}</a>", esc(&b.location), esc(&a.title)), &format!("<a href='{}'>{}</a>", esc(url), esc(&b.anchor)));
    let inner = format!("\n<p>\n  {html}\n</p>\n<p>\n  To check for other broken links, visit the <a href=\"{}\">Course Link Validator</a>\n</p>\n", esc(&validator));
    let rendered = store::Rendered {
        subject: format!("Content Link Error - {}, {}", a.title, a.context_name),
        body: notifications::with_footer(base, &format!("\n{text}\n\nTo check for other broken links, visit {validator}\n")),
        html_body: notifications::layout(base, &inner, None),
        url: Some(b.location.clone()),
        from_name: Some(a.context_name.clone()),
        reply_to_name: None,
    };
    let rendered = vec![rendered; plan.deliveries.len()];
    let _ = notifications::write_notice(pool, &n, &plan, (b.kind, a.id), Some(a.root_id), &rendered, *now, |_| {
        (format!("Content Link Error - {}", a.title), Some(validator.clone()),
         format!("\n\n{html}\n\nTo check for other broken links, visit the Course Link Validator"))
    }).await;
}
