//! `GET /courses/:course_id/content_exports` (`content_exports#index`, HTML)
//! for a course with no exports yet.

use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::{Crumb, esc};
use crate::page::{CourseShell, Page, Req, Shell};

pub(super) async fn index_html(State(app): State<AppState>, Path(raw_cid): Path<String>, req: Request) -> Response {
    crate::page::serve(app, req, move |req| index_page(req, raw_cid)).await
}

async fn index_page(req: Req, raw_cid: String) -> Result<Response, Fallback> {
    let cid: i64 = raw_cid.parse().map_err(|_| Fallback("non-numeric id"))?;
    if !req.ctx.app.test_mode {
        return Err(Fallback("content_exports#index authenticity_token"));
    }
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let ctx = CourseShell::load_any_root(&req, &shell, cid, &["read_as_admin"]).await?;
    // `authorized_action(@context, @current_user, [:read, :read_as_admin], all_rights: true)`
    if !(ctx.can("read") && ctx.can("read_as_admin")) {
        return Err(Fallback("content_exports#index unauthorized"));
    }
    let course = canvas_db::page_env_store::course_env(pool, cid)
        .await?
        .ok_or(Fallback("course env row"))?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    // `K5Mode`
    let account = Target::load(&fenv, ContextRef::Account(course.account_id))
        .await?
        .ok_or(Fallback("content_exports#index flag target"))?;
    if fenv.feature_enabled(&account, "canvas_for_elementary").await? {
        return Err(Fallback("content_exports#index k5 course"));
    }
    // The export list (`content_exports_visible_to`, `running`) isn't modeled.
    let has_exports = canvas_db::migrations_rows::course_has_content_exports(pool, cid).await?;
    if has_exports {
        return Err(Fallback("content_exports#index with exports"));
    }

    // `Courses::ExportWarnings#export_warnings`
    let (archived_scheme, archived_asg_scheme) =
        canvas_db::migrations_rows::course_export_warning_flags(pool, cid).await?;
    let mut warnings = Vec::new();
    if archived_scheme {
        warnings.push("The course is associated with an archived or deleted grading scheme and the grading scheme may not be exported.");
    }
    if archived_asg_scheme {
        warnings.push("Some assignments are associated with an archived or deleted grading scheme and the grading scheme may not be exported.");
    }

    // `@context.quizzes.active` (`order(:lock_at, :title, :id)`)
    let quizzes = canvas_db::migrations_rows::course_active_quiz_titles(pool, cid).await?;
    let expire_days: i64 = canvas_db::settings::get(pool, "content_exports_expire_after_days")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(30);

    let content = render(cid, &warnings, &quizzes, expire_days);
    let page = ctx.page(Page {
        title: Some("Content Exports".into()),
        crumbs: vec![Crumb::text("Content Exports")],
        active_tab: Some("settings"),
        js_bundles: vec!["content_exports"],
        context_in_env: true,
        content,
        ..Page::default()
    });
    crate::page::render(&req, &shell, page).await
}

/// `content_exports/index.html.erb` with no exports and no running export.
/// `form_tag` writes no `authenticity_token` with forgery protection off
/// (the test environment).
fn render(cid: i64, warnings: &[&str], quizzes: &[(i64, Option<String>)], expire_days: i64) -> String {
    let mut o = String::from("\n\n\n\n\n\n<div>\n  <h1>Content Exports</h1>\n\n\n");
    if !warnings.is_empty() {
        o.push_str("    <div class=\"export_messages\">\n      <div class=\"alert\">\n");
        for w in warnings {
            let _ = write!(o, "        <p>{}</p>\n", esc(w));
        }
        o.push_str("      </div>\n    </div>\n");
    }
    o.push_str(
        "\n  <div class=\"export_messages\" style=\"display: none;\">\n    <div class=\"alert-error error_message\"></div>\n  </div>\n\n  <hr aria-hidden=\"true\"/>\n\n  <div id=\"export_files\">\n  </div>\n\n",
    );
    if expire_days > 0 {
        let _ = write!(
            o,
            "    <p><em>Content export files cannot be downloaded after {expire_days} days.</em></p>\n"
        );
    }
    let _ = write!(
        o,
        "\n  <hr aria-hidden=\"true\"/>\n\n  <div class=\"form\" style=\"\">\n      \
<form id=\"exporter_form\" action=\"/courses/{cid}/content_exports\" accept-charset=\"UTF-8\" method=\"post\">\
<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n        <fieldset>\n          \
<h2>Export Type</h2>\n          <div>\n            \
<input type=\"radio\" name=\"export_type\" value=\"common_cartridge\" id=\"cc_export_radio\" checked>\n            \
<label for=\"cc_export_radio\">Course</label>\n          </div>\n          <div>\n            \
<input type=\"radio\" name=\"export_type\" value=\"qti\" id=\"qti_export_radio\">\n            \
<label for=\"qti_export_radio\">Quiz</label>\n            <div id=\"quiz_selection\" style=\"display:none;\">\n              \n\
<fieldset>\n  <legend>Select Quizzes to Export</legend>\n    <div style=\"overflow: auto; max-height: 200px\">\n    \
<input name=\"copy[all_quizzes]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
<input class=\"copy_all\" type=\"checkbox\" value=\"1\" checked=\"checked\" name=\"copy[all_quizzes]\" id=\"copy_all_quizzes\" />\
<label for=\"copy_all_quizzes\">All Quizzes</label>\n    <ul class=\"unstyled_list\" style=\"margin-left: 20px;\">\n"
    );
    for (id, title) in quizzes {
        // `mig_id(quiz, global: true)`: no CC export exists yet, so
        // `can_use_global_identifiers?` holds
        let key = super::cc_create_key(&format!("quizzes:quiz_{id}"), "", true);
        let _ = write!(
            o,
            "        <li>\n          \
<input name=\"copy[quizzes][{key}]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
<input class=\"quiz_item\" type=\"checkbox\" value=\"1\" checked=\"checked\" name=\"copy[quizzes][{key}]\" id=\"copy_quizzes_{key}\" />\n          \
<label for=\"copy_quizzes_{key}\">{}</label>\n        </li>\n",
            esc(title.as_deref().unwrap_or(""))
        );
    }
    o.push_str(
        "    </ul>\n  </div>\n</fieldset>\n\n            </div>\n          </div>\n        </fieldset>\n\n        \
<div style=\"margin-top: 20px;\">\n          \
<button type=\"submit\" class=\"submit_button btn btn-primary\">Create Export</button>\n        </div>\n        \
<div class=\"clear\"></div>\n</form>  </div>\n\n  \
<div class=\"progress_bar_holder\" style=\"display: none; margin-top: 10px;\">\n      \
<div class=\"export_progress\"></div>\n        <div class=\"progress_message\">\n          \
The export process has started. This can take a while for large courses. <em>You can leave the page</em> and you&#39;ll get an email when the export is complete.\n        \
</div>\n  </div>\n\n</div>\n\n",
    );
    o
}
