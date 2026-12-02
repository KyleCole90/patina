//! `GET /dashboard/eportfolios` (`eportfolios#user_index`, `user_index.html.erb`).

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_db::eportfolios as store;
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, json};

use super::{Env, EportfolioRow};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, Crumb, Page, Req, Shell, nav};
use crate::redirect::html_escape as h;

pub(super) async fn html_user_index(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, user_index_page).await
}

/// What the view needs, read while `Env` borrows the request as a [`Call`].
struct View {
    portfolios: Vec<(EportfolioRow, usize)>,
    can_create: bool,
}

async fn user_index_page(req: Req) -> Result<Response, Fallback> {
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call).await;
    let Call { mut ctx, params, .. } = call;
    ctx.localized = true;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    render(&req, view?).await
}

async fn load(call: &Call) -> Result<View, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback("page without a login"))?;
    // `before_action :verified_user_check`
    let e = Env::new(call, true, false).await?;
    if e.root_settings.truthy("horizon_account") {
        return Err(Fallback("eportfolios load_canvas_career"));
    }
    if matches!(e.root_settings.get("enable_eportfolios"), Some(yaml_rust2::Yaml::Boolean(true))) {
        return Err(Fallback("eportfolio deprecation notice flag"));
    }
    if !canvas_db::inbox_store::request_zone_is_utc(e.pool, me, call.ctx.domain_root_account.id).await? {
        return Err(Fallback("eportfolios user_index non-UTC time zone"));
    }
    let facts = e.load_facts(&[me]).await?;
    // `tab_enabled?(UserProfile::TAB_EPORTFOLIOS)`
    if !e.eportfolios_enabled(&facts, me) {
        return Err(Fallback("eportfolios tab disabled"));
    }
    let can_create = e.can_create_eportfolio(&facts).await?;
    // `@current_user.eportfolios.active.order(:updated_at)`
    let list: Vec<EportfolioRow> = store::list_user_eportfolios(e.pool, me, false).await?;
    if list.windows(2).any(|w| w[0].updated_at == w[1].updated_at) {
        return Err(Fallback("eportfolios updated_at ties"));
    }
    let mut portfolios = Vec::with_capacity(list.len());
    for p in list {
        let n = store::list_entries_for_eportfolio(e.pool, p.id).await?.len();
        portfolios.push((p, n));
    }
    Ok(View { portfolios, can_create })
}

/// `datetime_string(t)` in UTC: `Nov 28 at 7:37am`, the year when it isn't this one.
pub(super) fn datetime_string(t: NaiveDateTime, now: NaiveDateTime) -> String {
    let date = if t.year() == now.year() { t.format("%b %-d").to_string() } else { t.format("%b %-d, %Y").to_string() };
    let time = if t.minute() == 0 { t.format("%-l%P").to_string() } else { t.format("%-l:%M%P").to_string() };
    format!("{date} at {}", time.trim())
}

async fn render(req: &Req, v: View) -> Result<Response, Fallback> {
    let shell = Shell::load(req).await?;
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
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
    env.insert("show_eportfolio_deprecation_notice".into(), json!(false));

    let l = shell.locale.as_str();
    let dir_left = crate::i18n::direction(l, "left");
    let h1 = h(&crate::i18n::t(l, "eportfolios.user_index.headers.eportfolios", "ePortfolios", &[]));
    let mut content = format!(
        "<div id=\"eportfolio_portal_mount\"></div>\n<h1 class=\"screenreader-only\">{h1}</h1>\n"
    );
    if v.portfolios.is_empty() {
        let what_h = h(&crate::i18n::t(l, "eportfolios.user_index.headers.what", "What's an ePortfolio?", &[]));
        let details = if l == "en" {
            "<p>ePortfolios are a place where you can display and discuss the significant\nsubmissions and experiences that are happening during your learning\nprocess. You can use an ePortfolio to:</p>\n\n<ul>\n<li>Display the papers you&#39;re proud of for more than just your instructor to see</li>\n<li>Talk about all the thought and work that went into your class submissions</li>\n<li>Gather an overview of your educational experience as a whole</li>\n<li>Share your work with friends, future employers, etc.</li>\n</ul>\n\n<p>ePortfolios can be public for everyone to see, or private so only those you\nallow can see, and you can change that setting at any time.</p>\n\n<p>Ready to get started?</p>".to_string()
        } else {
            let md = crate::i18n::t(l, "eportfolios.user_index.what.details", "", &[]);
            render_simple_markdown(&md)
        };
        content += &format!("<div id=\"whats_an_eportfolio\">\n<h2>{what_h}</h2>\n{details}\n</div>\n");
    } else {
        let my_h = h(&crate::i18n::t(l, "eportfolios.user_index.headers.my_eportfolios", "My ePortfolios", &[]));
        content += &format!("<h2>{my_h}</h2>\n<ul class=\"unstyled_list\" style=\"padding-{dir_left}: 20px;\">\n");
        for (p, n) in &v.portfolios {
            let spam = match p.spam_status.as_deref() {
                Some("flagged_as_possible_spam") => format!(
                    "&nbsp;<i class=\"icon-warning\"></i>&nbsp;{}\n",
                    h(&crate::i18n::t_inferred(l, "Flagged as possible spam", &[]))
                ),
                Some("marked_as_spam") => format!(
                    "&nbsp;<i class=\"icon-warning\"></i>&nbsp;{}\n",
                    h(&crate::i18n::t_inferred(l, "Marked as spam", &[]))
                ),
                _ => String::new(),
            };
            let entry_count = crate::i18n::t_count_wrapped(
                l,
                "eportfolios.eportfolio.entry_count",
                "*1* page",
                "*%{count}* pages",
                *n as i64,
                &[],
                &["<span class=\"entry_count\">\\1</span>"],
            );
            let updated_span = format!(
                "<span class=\"updated_at\">{}</span>",
                h(&crate::i18n::datetime_string_event(l, p.updated_at, now))
            );
            let updated_text = crate::i18n::t(
                l,
                "eportfolios.eportfolio.updated_at",
                "last updated %{updated_at}",
                &[("updated_at", &updated_span)],
            );
            content += &format!(
                "<li id=\"portfolio_{id}\" style=\" display: block; margin-bottom: 20px;\">
  <a href=\"/eportfolios/{id}\" class=\"icon-folder\" style=\"font-size: 1.2em;\"><span class=\"name\">{name}</span></a>
  {spam}<div style=\"padding-{dir_left}: 30px;\">
    {entry_count}
    &nbsp;&nbsp;&nbsp;&nbsp;
    {updated_text}
  </div>
</li>\n",
                id = p.id,
                name = h(p.name.as_deref().unwrap_or("")),
            );
        }
        content += "</ul>\n";
    }
    content += "<div id='create_portfolio_form_mount'></div>\n";
    let me = shell.user.id;
    let page = Page {
        title: Some(crate::i18n::t(l, "eportfolios.user_index.page_title", "My ePortfolios", &[])),
        js_bundles: vec!["eportfolio"],
        env,
        crumbs: vec![
            Crumb::link(shell.user.short_name().to_string(), format!("{}/about/{me}", shell.base_url)),
            Crumb::text(crate::i18n::t(l, "eportfolios.crumb", "ePortfolios", &[])),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("eportfolios"),
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        content,
        right_side: Some(if v.can_create { "<div id=\"create_portfolio_mount\"></div>".into() } else { " ".into() }),
        ..Page::default()
    };
    page::render(req, &shell, page).await
}

/// Renders paragraphs and `* ` bullet lists from `mt('what.details', ...)` like Rails' `mt`.
fn render_simple_markdown(md: &str) -> String {
    let mut out = Vec::new();
    for block in md.trim().split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        if lines.iter().all(|l| l.trim_start().starts_with("* ")) {
            let mut ul = String::from("<ul>\n");
            for l in lines {
                let item = l.trim_start().strip_prefix("* ").unwrap_or(l);
                ul.push_str(&format!("<li>{}</li>\n", h(item)));
            }
            ul.push_str("</ul>");
            out.push(ul);
        } else {
            out.push(format!("<p>{}</p>", h(&lines.join("\n"))));
        }
    }
    out.join("\n\n")
}
