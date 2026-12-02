//! `GET /dashboard/data_exports` (`content_exports#index` on `@current_user`).

use std::fmt::Write as _;

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_db::migrations_rows as mdb;
use serde_json::{Map, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::Crumb;
use crate::page::{self, Page, Req, Shell};

pub(super) async fn user_index_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, user_index_page).await
}

async fn user_index_page(req: Req) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;

    // `@context = @current_user`: `content_exports_visible_to(@current_user)`
    let has_exports = mdb::user_has_content_exports(pool, me).await?;
    if has_exports {
        return Err(Fallback("content_exports#index user with exports"));
    }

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
    let content = render(has_subs, expire_days, csrf.as_deref());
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
        title: Some("Download Submissions".into()),
        crumbs: vec![Crumb::text("Download Submissions")],
        tabs: None,
        active_tab: Some("settings"),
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

fn render(has_subs: bool, expire_days: i64, csrf: Option<&str>) -> String {
    let mut o = String::from(
        "\n\n\n\n\n\n<div>\n  <h1>Download Submissions</h1>\n\n    \
         <p>Creating a Submission Export will allow you to download a zip file of all your assignment submissions in all of your present and past courses. This could be a big file, so it may take a while. You can navigate away from the page and come back later.</p>\n\n\n  \
         <div class=\"export_messages\" style=\"display: none;\">\n    <div class=\"alert-error error_message\"></div>\n  </div>\n\n  \
         <hr aria-hidden=\"true\"/>\n\n  <div id=\"export_files\">\n  </div>\n\n",
    );
    if expire_days > 0 {
        let _ = write!(
            o,
            "    <p><em>Content export files cannot be downloaded after {expire_days} days.</em></p>\n"
        );
    }
    o.push_str("\n  <hr aria-hidden=\"true\"/>\n\n  <div class=\"form\" style=\"\">\n");
    if has_subs {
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
        o.push_str(
            "\n          <div>\n            \
             <button type=\"submit\" class=\"submit_button btn btn-primary\">Create Export</button>\n          </div>\n          \
             <div class=\"clear\"></div>\n</form>",
        );
    } else {
        o.push_str("        You currently have no submissions to export.\n");
    }
    o.push_str(
        "  </div>\n\n  <div class=\"progress_bar_holder\" style=\"display: none; margin-top: 10px;\">\n      \
         <div class=\"export_progress\"></div>\n  </div>\n\n</div>\n\n",
    );
    o
}
