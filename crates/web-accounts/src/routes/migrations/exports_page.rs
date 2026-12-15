//! `GET /courses/:course_id/content_exports` (`content_exports#index`, HTML).

use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows as mdb;
use canvas_flags::{Env, Target};
use chrono::TimeDelta;

use crate::AppState;
use crate::api::Fallback;
use crate::page::nav::{Crumb, esc};
use crate::page::{CourseShell, Page, Req, Shell};

pub(super) async fn index_html(State(app): State<AppState>, Path(raw_cid): Path<String>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| index_page(req, raw_cid, headers)).await
}

async fn index_page(mut req: Req, raw_cid: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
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

    let (exports, current_export_id) =
        mdb::web_export_page_rows(pool, "Course", cid, shell.user.id, true).await?;
    let use_global = !mdb::course_has_local_id_cc_export(pool, cid).await?;

    let l = shell.locale.as_str();
    let now = req.ctx.clock.now_naive();
    let zone = if exports.iter().any(|e| e.workflow_state == "exported") {
        Some(shell.zone()?)
    } else {
        None
    };

    // `Courses::ExportWarnings#export_warnings`
    let (archived_scheme, archived_asg_scheme) = mdb::course_export_warning_flags(pool, cid).await?;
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
    let quizzes = mdb::course_active_quiz_titles(pool, cid).await?;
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

    let export_files_html = render_export_files(
        l,
        &shell.base_url,
        &req.path,
        &exports,
        expire_days,
        disable_verified || disable_verifier,
        now,
        zone.as_ref(),
    );
    let title = crate::i18n::t(l, "content_exports.index.content_exports", "Content Exports", &[]);
    let content = render(
        l,
        cid,
        &warnings,
        &export_files_html,
        &quizzes,
        use_global,
        expire_days,
        current_export_id,
        csrf.as_deref(),
    );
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

/// Renders the `<p>` entries inside `<div id="export_files">` for `content_exports/index.html.erb`.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_export_files(
    l: &str,
    base_url: &str,
    req_path: &str,
    exports: &[mdb::WebExportPageRow],
    expire_days: i64,
    no_verifier: bool,
    now: chrono::NaiveDateTime,
    zone: Option<&crate::routes::calendar::tz::CalTz>,
) -> String {
    let mut out = String::new();
    let cutoff = if expire_days > 0 {
        Some(now - TimeDelta::days(expire_days))
    } else {
        None
    };
    for e in exports {
        if matches!(e.workflow_state.as_str(), "created" | "exporting") {
            continue;
        }
        if e.workflow_state != "exported" {
            continue;
        }
        let local_dt = zone.map_or(e.created_at, |z| z.utc_to_local(e.created_at));
        let local_now = zone.map_or(now, |z| z.utc_to_local(now));
        let iso = match zone {
            Some(z) if !z.is_utc() => {
                let off = z.offset_at_utc(e.created_at);
                let sign = if off < 0 { '-' } else { '+' };
                let abs = off.unsigned_abs();
                format!(
                    "{}{sign}{:02}:{:02}",
                    local_dt.format("%Y-%m-%dT%H:%M:%S"),
                    abs / 3600,
                    (abs % 3600) / 60
                )
            }
            _ => format!("{}Z", e.created_at.format("%Y-%m-%dT%H:%M:%S")),
        };
        let dt_str = crate::i18n::datetime_string_event(l, local_dt, local_now);
        let date = format!(
            "<span class=\"created_at time_ago_date\" data-timestamp=\"{iso}\">{dt_str}</span>"
        );
        let href = match (e.attachment_id, e.attachment_uuid.as_deref()) {
            (Some(aid), Some(uuid)) if !no_verifier && !uuid.is_empty() => {
                format!("{base_url}/files/{aid}/download?verifier={uuid}")
            }
            (Some(aid), _) => format!("{base_url}/files/{aid}/download"),
            (None, _) => req_path.to_string(),
        };
        let wrapper = format!("<a href=\"{}\">\\1</a>", esc(&href));
        let expired = cutoff.is_some_and(|c| !e.has_content_share && e.created_at < c);
        const DATE_PH: &str = "__W21_DATE_SPAN__";
        let line = if expired {
            crate::i18n::t_wrapped(
                l,
                "",
                "Course Export from %{date} (file not available)",
                &[("date", DATE_PH)],
                &[],
            )
            .replace(DATE_PH, &date)
        } else {
            let tpl = match e.export_type.as_deref() {
                Some("common_cartridge") => Some("*Course Export from %{date}*"),
                Some("qti") => Some("*QTI Export from %{date}*"),
                Some("user_data") => Some("*User Data Export from %{date}*"),
                Some("zip") => Some("*File Export from %{date}*"),
                _ => None,
            };
            match tpl {
                Some(default) => crate::i18n::t_wrapped(
                    l,
                    "",
                    default,
                    &[("date", DATE_PH)],
                    &[&wrapper],
                )
                .replace(DATE_PH, &date),
                None => String::new(),
            }
        };
        let _ = write!(out, "          <p>\n              {line}\n          </p>\n");
    }
    out
}

/// `content_exports/index.html.erb`.
#[allow(clippy::too_many_arguments)]
fn render(
    l: &str,
    cid: i64,
    warnings: &[String],
    export_files_html: &str,
    quizzes: &[(i64, Option<String>)],
    use_global: bool,
    expire_days: i64,
    current_export_id: Option<i64>,
    csrf: Option<&str>,
) -> String {
    let heading = crate::i18n::t(l, "content_exports.index.content_exports", "Content Exports", &[]);
    let mut o = format!("\n\n\n\n\n\n<div>\n  <h1>{}</h1>\n\n\n", esc(&heading));
    if !warnings.is_empty() {
        o.push_str("    <div class=\"export_messages\">\n      <div class=\"alert\">\n");
        for w in warnings {
            let _ = write!(o, "        <p>{}</p>\n", esc(w));
        }
        o.push_str("      </div>\n    </div>\n");
    }
    let _ = write!(
        o,
        "\n  <div class=\"export_messages\" style=\"display: none;\">\n    <div class=\"alert-error error_message\"></div>\n  </div>\n\n  <hr aria-hidden=\"true\"/>\n\n  <div id=\"export_files\">\n{export_files_html}  </div>\n\n",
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
    let form_style = if current_export_id.is_some() { "display: none;" } else { "" };
    let csrf_input = match csrf {
        Some(tok) => format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{tok}\" autocomplete=\"off\" />"),
        None => String::new(),
    };
    let _ = write!(
        o,
        "\n  <hr aria-hidden=\"true\"/>\n\n  <div class=\"form\" style=\"{form_style}\">\n      \
<form id=\"exporter_form\" action=\"/courses/{cid}/content_exports\" accept-charset=\"UTF-8\" method=\"post\">\
<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf_input}\n        <fieldset>\n          \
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
        let key = super::cc_create_key(&format!("quizzes:quiz_{id}"), "", use_global);
        let _ = write!(
            o,
            "        <li>\n          \
<input name=\"copy[quizzes][{key}]\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
<input class=\"quiz_item\" type=\"checkbox\" value=\"1\" checked=\"checked\" name=\"copy[quizzes][{key}]\" id=\"copy_quizzes_{key}\" />\n          \
<label for=\"copy_quizzes_{key}\">{}</label>\n        </li>\n",
            esc(title.as_deref().unwrap_or(""))
        );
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
        "    </ul>\n  </div>\n</fieldset>\n\n            </div>\n          </div>\n        </fieldset>\n\n        \
<div style=\"margin-top: 20px;\">\n          \
<button type=\"submit\" class=\"submit_button btn btn-primary\">{}</button>\n        </div>\n        \
<div class=\"clear\"></div>\n</form>  </div>\n\n  \
<div class=\"progress_bar_holder\" style=\"{prog_style}\">\n      \
<div class=\"export_progress\"></div>\n        <div class=\"progress_message\">\n          \
{progress_msg}\n        \
</div>\n  </div>\n{current_div}\n</div>\n\n",
        esc(&create_export),
    );
    o
}
