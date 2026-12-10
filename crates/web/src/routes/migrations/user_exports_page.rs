//! `GET /dashboard/data_exports` (`content_exports#index` on `@current_user`).

use std::fmt::Write as _;

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows as mdb;
use canvas_flags::{Env, Target};
use serde_json::{Map, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::Crumb;
use crate::page::{self, Page, Req, Shell};

pub(super) async fn user_index_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, user_index_page).await
}

async fn user_index_page(mut req: Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let site_admin_t = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;
    let disable_verified = fenv
        .feature_enabled(&site_admin_t, "disable_verified_content_export_links")
        .await?;
    let disable_verifier = fenv
        .feature_enabled(&site_admin_t, "disable_file_verifier_access")
        .await?;

    // `@context = @current_user`: `content_exports_visible_to(@current_user)`
    let (exports, current_export_id) =
        mdb::web_export_page_rows(pool, "User", me, me, false).await?;
    let now = req.ctx.clock.now_naive();
    let zone = if exports.iter().any(|e| e.workflow_state == "exported") {
        Some(shell.zone()?)
    } else {
        None
    };

    let has_subs = mdb::user_has_submissions(pool, me).await?;
    let expire_days: i64 = canvas_db::settings::get(pool, "content_exports_expire_after_days")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(30);

    let csrf = if req.ctx.app.test_mode {
        None
    } else {
        let mut pad = [0u8; 32];
        let _ = getrandom::fill(&mut pad);
        Some(canvas_core::csrf::mask(&req.ctx.csrf.token, pad))
    };
    let export_files_html = super::exports_page::render_export_files(
        l,
        &shell.base_url,
        &req.path,
        &exports,
        expire_days,
        disable_verified || disable_verifier,
        now,
        zone.as_ref(),
    );
    let title = crate::i18n::t(l, "content_exports.index.user_data_exports", "Download Submissions", &[]);
    let content = render(
        l,
        &title,
        &export_files_html,
        has_subs,
        expire_days,
        current_export_id,
        csrf.as_deref(),
    );
    let mut env = Map::new();
    env.insert(
        "current_context".into(),
        json!({
            "id": me.to_string(),
            "name": shell.user.name.clone().unwrap_or_default(),
            "type": "User",
            "url": format!("{}/about/{me}", shell.base_url),
        }),
    );
    let page = Page {
        title: Some(title.clone()),
        crumbs: vec![Crumb::text(title)],
        tabs: None,
        active_tab: Some("settings".into()),
        js_bundles: vec!["content_exports"],
        js_env_from_view: true,
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        extra_features: vec![
            ("canvas_k6_theme", json!(false)),
            ("lti_asset_processor_course", json!(false)),
        ],
        env,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

fn render(
    l: &str,
    title: &str,
    export_files_html: &str,
    has_subs: bool,
    expire_days: i64,
    current_export_id: Option<i64>,
    csrf: Option<&str>,
) -> String {
    let esc = crate::redirect::html_escape;
    let h1 = esc(title);
    let friendly = esc(&crate::i18n::t_inferred(
        l,
        "Creating a Submission Export will allow you to download a zip file of all your assignment submissions in all of your present and past courses. This could be a big file, so it may take a while. You can navigate away from the page and come back later.",
        &[],
    ));
    let mut o = format!(
        "\n\n\n\n\n\n<div>\n  <h1>{h1}</h1>\n\n    \
         <p>{friendly}</p>\n\n\n  \
         <div class=\"export_messages\" style=\"display: none;\">\n    <div class=\"alert-error error_message\"></div>\n  </div>\n\n  \
         <hr aria-hidden=\"true\"/>\n\n  <div id=\"export_files\">\n{export_files_html}  </div>\n\n",
    );
    if expire_days > 0 {
        let days_s = expire_days.to_string();
        let exp_msg = esc(&crate::i18n::t_inferred(
            l,
            "Content export files cannot be downloaded after %{days} days.",
            &[("days", &days_s)],
        ));
        let _ = write!(o, "    <p><em>{exp_msg}</em></p>\n");
    }
    let form_style = if current_export_id.is_some() { "display: none;" } else { "" };
    let _ = write!(o, "\n  <hr aria-hidden=\"true\"/>\n\n  <div class=\"form\" style=\"{form_style}\">\n");
    if has_subs {
        let btn = esc(&crate::i18n::t(l, "content_exports.index.buttons.create_export", "Create Export", &[]));
        o.push_str(
            "        <form id=\"exporter_form\" action=\"/dashboard/data_exports\" accept-charset=\"UTF-8\" method=\"post\">\
             <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />",
        );
        if let Some(tok) = csrf {
            let _ = write!(
                o,
                "<input type=\"hidden\" name=\"authenticity_token\" value=\"{tok}\" autocomplete=\"off\" />"
            );
        }
        let _ = write!(
            o,
            "\n          <div>\n            \
             <button type=\"submit\" class=\"submit_button btn btn-primary\">{btn}</button>\n          </div>\n          \
             <div class=\"clear\"></div>\n</form>"
        );
    } else {
        let no_subs = esc(&crate::i18n::t(
            l,
            "content_exports.index.no_submissions",
            "You currently have no submissions to export.",
            &[],
        ));
        let _ = write!(o, "        {no_subs}\n");
    }
    let prog_style = if current_export_id.is_some() {
        " margin-top: 10px;"
    } else {
        "display: none; margin-top: 10px;"
    };
    let current_div = match current_export_id {
        Some(eid) => format!("\n    <div id=\"current_export_id\" style=\"display: none;\">{eid}</div>\n"),
        None => String::new(),
    };
    let _ = write!(
        o,
        "  </div>\n\n  <div class=\"progress_bar_holder\" style=\"{prog_style}\">\n      \
         <div class=\"export_progress\"></div>\n  </div>\n{current_div}\n</div>\n\n",
    );
    o
}
