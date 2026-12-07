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
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| index_page(req, raw_cid, headers)).await
}

async fn index_page(mut req: Req, raw_cid: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    if !req.ctx.app.test_mode {
        return Err(Fallback("content_exports#index authenticity_token"));
    }
    req.ctx.localized = true;
    // require_user (a logged-out viewer falls back here), then the context
    let shell = Shell::load(&req).await?;
    let cid = match crate::routes::courses::page_course_id(&req, &raw_cid, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = req.ctx.app.db.default_pool();
    let ctx = CourseShell::load_any_root(&req, &shell, cid, &["read_as_admin"]).await?;
    // `authorized_action(@context, @current_user, [:read, :read_as_admin], all_rights: true)`
    if !(ctx.can("read") && ctx.can("read_as_admin")) {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            ..crate::page::error_pages::ErrorAt::new("Course", cid, None)
        }));
    }
    let course = canvas_db::page_env_store::course_env(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    // `K5Mode`
    let account = Target::existing(&fenv, ContextRef::Account(course.account_id))
        .await?;
    if fenv.feature_enabled(&account, "canvas_for_elementary").await? {
        return Err(Fallback("content_exports#index k5 course"));
    }
    // The export list (`content_exports_visible_to`, `running`) isn't modeled.
    let has_exports = canvas_db::migrations_rows::course_has_content_exports(pool, cid).await?;
    if has_exports {
        return Err(Fallback("content_exports#index with exports"));
    }

    let l = shell.locale.as_str();
    // `Courses::ExportWarnings#export_warnings`
    let (archived_scheme, archived_asg_scheme) =
        canvas_db::migrations_rows::course_export_warning_flags(pool, cid).await?;
    let mut warnings = Vec::new();
    if archived_scheme {
        warnings.push(crate::i18n::t_inferred(
            l,
            "The course is associated with an archived or deleted grading scheme and the grading scheme may not be exported.",
            &[],
        ));
    }
    if archived_asg_scheme {
        warnings.push(crate::i18n::t_inferred(
            l,
            "Some assignments are associated with an archived or deleted grading scheme and the grading scheme may not be exported.",
            &[],
        ));
    }

    // `@context.quizzes.active` (`order(:lock_at, :title, :id)`)
    let quizzes = canvas_db::migrations_rows::course_active_quiz_titles(pool, cid).await?;
    let expire_days: i64 = canvas_db::settings::get(pool, "content_exports_expire_after_days")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(30);

    let title = crate::i18n::t(l, "content_exports.index.content_exports", "Content Exports", &[]);
    let content = render(l, cid, &warnings, &quizzes, expire_days);
    let page = ctx.page(Page {
        title: Some(title.clone()),
        crumbs: vec![Crumb::text(title)],
        active_tab: Some("settings".into()),
        js_bundles: vec!["content_exports"],
        js_env_from_view: true,
        context_in_env: true,
        content,
        ..Page::default()
    });
    crate::page::render(&req, &shell, page).await
}

/// `content_exports/index.html.erb` with no exports and no running export.
/// `form_tag` writes no `authenticity_token` with forgery protection off
/// (the test environment).
fn render(l: &str, cid: i64, warnings: &[String], quizzes: &[(i64, Option<String>)], expire_days: i64) -> String {
    let heading = crate::i18n::t(l, "content_exports.index.content_exports", "Content Exports", &[]);
    let mut o = format!("\n\n\n\n\n\n<div>\n  <h1>{}</h1>\n\n\n", esc(&heading));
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
        let days_str = expire_days.to_string();
        let notice = crate::i18n::t_inferred(
            l,
            "Content export files cannot be downloaded after %{days} days.",
            &[("days", &days_str)],
        );
        let _ = write!(o, "    <p><em>{}</em></p>\n", esc(&notice));
    }
    let dir_left = crate::i18n::direction(l, "left");
    let export_type = crate::i18n::t(l, "content_exports.index.export_type", "Export Type", &[]);
    let course_label = crate::i18n::t(l, "content_exports.index.labels.course", "Course", &[]);
    let quiz_label = crate::i18n::t(l, "content_exports.index.labels.quiz", "Quiz", &[]);
    let select_quizzes = crate::i18n::t(l, "content_exports.quiz_export_checklist.select_quizzes", "Select Quizzes to Export", &[]);
    let all_quizzes = crate::i18n::t(l, "content_exports.quiz_export_checklist.labels.all_quizzes", "All Quizzes", &[]);
    let create_export = crate::i18n::t(l, "content_exports.index.buttons.create", "Create Export", &[]);
    let progress_msg = crate::i18n::t_wrapped(
        l,
        "content_exports.index.message.export_started",
        "The export process has started. This can take a while for large courses. *You can leave the page* and you'll get an email when the export is complete.",
        &[],
        &["<em>\\1</em>"],
    );
    let _ = write!(
        o,
        "\n  <hr aria-hidden=\"true\"/>\n\n  <div class=\"form\" style=\"\">\n      \
<form id=\"exporter_form\" action=\"/courses/{cid}/content_exports\" accept-charset=\"UTF-8\" method=\"post\">\
<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n        <fieldset>\n          \
<h2>{}</h2>\n          <div>\n            \
<input type=\"radio\" name=\"export_type\" value=\"common_cartridge\" id=\"cc_export_radio\" checked>\n            \
<label for=\"cc_export_radio\">{}</label>\n          </div>\n          <div>\n            \
<input type=\"radio\" name=\"export_type\" value=\"qti\" id=\"qti_export_radio\">\n            \
<label for=\"qti_export_radio\">{}</label>\n            <div id=\"quiz_selection\" style=\"display:none;\">\n              \n\
<fieldset>\n  <legend>{}</legend>\n    <div style=\"overflow: auto; max-height: 200px\">\n    \
<input name=\"copy[all_quizzes]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
<input class=\"copy_all\" type=\"checkbox\" value=\"1\" checked=\"checked\" name=\"copy[all_quizzes]\" id=\"copy_all_quizzes\" />\
<label for=\"copy_all_quizzes\">{}</label>\n    <ul class=\"unstyled_list\" style=\"margin-{dir_left}: 20px;\">\n",
        esc(&export_type),
        esc(&course_label),
        esc(&quiz_label),
        esc(&select_quizzes),
        esc(&all_quizzes),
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
    let _ = write!(
        o,
        "    </ul>\n  </div>\n</fieldset>\n\n            </div>\n          </div>\n        </fieldset>\n\n        \
<div style=\"margin-top: 20px;\">\n          \
<button type=\"submit\" class=\"submit_button btn btn-primary\">{}</button>\n        </div>\n        \
<div class=\"clear\"></div>\n</form>  </div>\n\n  \
<div class=\"progress_bar_holder\" style=\"display: none; margin-top: 10px;\">\n      \
<div class=\"export_progress\"></div>\n        <div class=\"progress_message\">\n          \
{progress_msg}\n        \
</div>\n  </div>\n\n</div>\n\n",
        esc(&create_export),
    );
    o
}
