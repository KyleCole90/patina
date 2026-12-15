//! `assignments#show` for an `external_tool` assignment:
//! `content_tag_redirect` renders `lti/framed_launch` with the
//! `assignments/lti_header` prepended and `context_modules/tool_sequence_footer`
//! appended.

use axum::response::Response;
use serde_json::{Map, Value, json};

use super::{Fallback, Page, Req, Shell};
use crate::page::nav::esc;
use crate::page::{self, CourseShell, Crumb};
use crate::routes::lti::{AssignmentLaunchArgs, assignment_launch, assignment_launch_borderless};

/// The student overview (`assignments/_student_assignment_overview`), when
/// the viewer participates as a student.
pub(super) struct Overview {
    pub due: Option<(String, String)>,
    pub points: Option<String>,
    pub submitting: String,
    /// (`@current_user_submission&.attempt || 0`, the allowed attempts plus
    /// its extra attempts) when `allowed_attempts > 0`
    pub attempts: Option<(i64, i64)>,
    pub available: Option<(String, Option<String>)>,
}

pub(super) struct ToolPage<'a> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub assignment_group_id: Option<i64>,
    pub title: &'a str,
    pub points_possible: Option<f64>,
    pub lti_context_id: Option<&'a str>,
    pub submission_types: &'a str,
    pub omit_from_final_grade: bool,
    pub description: &'a str,
    pub overview: Option<Overview>,
    /// `can_do(@assignment, @current_user, :update)`
    pub can_update: bool,
    pub can_edit_assignments: bool,
    pub can_view_sg_link: bool,
    pub rubrics: ToolRubrics,
    pub sidebar: Option<(String, bool)>,
    pub xhr: bool,
    /// `@assignment.quiz_lti?`: no rubric partials
    pub quiz_lti: bool,
    /// `set_return_url` for a `quiz_lti?` assignment
    pub quiz_return_url: Option<String>,
    /// `@module_tag`: `@assignment.context_module_tags.first`
    pub module_tag_id: Option<i64>,
    /// `MarkDonePresenter`: (item id, module id, checked?) when it `has_requirement?`
    pub mark_done: Option<(i64, i64, bool)>,
    /// `display=borderless` (`assignments#tool_launch`)
    pub borderless: bool,
    /// the show page's `js_env` so far
    pub env: Map<String, Value>,
}

pub(super) async fn render(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    p: ToolPage<'_>,
) -> Result<Response, Fallback> {
    let module_tag_id = if let Some(raw) = req.params.get("module_item_id") {
        let id = crate::api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
        let tag = canvas_db::modules_rows::content_tags_by_ids(req.ctx.app.db.default_pool(), &[id]).await?
            .into_iter().find(|t| t.context_id == p.course_id && t.context_type == "Course"
                && t.tag_type.as_deref() == Some("context_module") && !t.deleted())
            .ok_or(Fallback::NOT_FOUND)?;
        Some(tag.id)
    } else {
        p.module_tag_id
    };
    let args = AssignmentLaunchArgs {
        course_id: p.course_id,
        assignment_id: p.assignment_id,
        title: p.title,
        points_possible: p.points_possible,
        lti_context_id: p.lti_context_id,
        submission_types: p.submission_types,
        quiz_lti: p.quiz_lti,
        quiz_return_url: p.quiz_return_url.clone(),
    };
    let launched = if p.borderless {
        assignment_launch_borderless(req, shell, &args).await?
    } else {
        assignment_launch(req, shell, &args).await?
    };
    // `log_asset_access(@assignment, "assignments", @assignment.assignment_group)`
    // runs in `assignments#show` before `content_tag_redirect`.
    if let Some(login) = req.ctx.login.as_ref() {
        let pool = req.ctx.app.db.default_pool();
        let me = login.user.id;
        let group = p.assignment_group_id.map_or_else(|| "unknown".into(), |g| format!("assignment_group_{g}"));
        let membership = canvas_db::assignments_store::context_enrollment_type(pool, p.course_id, me)
            .await
            .map_err(Fallback::after_write)?;
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            me,
            p.course_id,
            ctx.course.root_account_id,
            &format!("assignment_{}", p.assignment_id),
            "assignments",
            &group,
            membership.as_deref(),
            Some(p.title),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    // no tool matches the tag: Rails' flash and redirect
    let launch = match launched {
        Ok(launch) => launch,
        Err(redirect) => return Ok(crate::routes::auth::login_redirect::cache_buster(p.xhr, redirect)),
    };
    let display = launch.display_type.as_str();
    let in_rce = display == "in_rce";
    let append = !matches!(display, "full_width" | "borderless" | "full_width_with_nav" | "in_rce");
    let prepend = append && display != "in_nav_context";
    let cid = p.course_id;
    let base = &shell.base_url;
    let l = shell.locale.as_str();
    let tr = |text| esc(&crate::i18n::t_inferred(l, text, &[]));

    // `js_env` keys in the order Rails first sets them
    let mut env = Map::new();
    for (k, v) in p.env {
        let after_media = k == "media_comment_asset_string";
        let v = if k == "ASSIGNMENT_POINTS_POSSIBLE" { json!(p.points_possible) } else { v };
        env.insert(k, v);
        if after_media {
            env.insert("LTI_TOOL".into(), json!("true"));
            env.insert("LTI_TOOL_ID".into(), json!(launch.tool_id));
            env.insert("LTI_TOOL_SELECTION_WIDTH".into(), launch.selection_width.clone());
            env.insert("LTI_TOOL_SELECTION_HEIGHT".into(), launch.selection_height.clone());
        }
    }
    if !launch.new_tab {
        env.insert("redirect_return_success_url".into(), json!(launch.success_url));
        env.insert("redirect_return_cancel_url".into(), json!(launch.success_url));
    }
    env.insert("LTI_TOOL_FORM_ID".into(), json!(launch.tool_form_id));
    if let Some(delay) = &launch.form_submit_delay {
        env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    if !in_rce && p.can_update && p.rubrics.component.is_some() {
        // `shared/_rubric_dialog`
        env.insert(
            "context_rubric_associations_url".into(),
            json!(format!("/courses/{cid}/rubric_associations")),
        );
    }

    let mut html = String::with_capacity(16384);
    if prepend {
        // `assignments/_lti_header`
        if p.omit_from_final_grade {
            html.push_str(&format!(
                "  <div class=\"alert alert-info omit-from-final-warning\">\n    {}\n  </div>\n",
                tr("This assignment does not count toward the final grade."),
            ));
        }
        html.push_str(&format!(
            "<div id='assignment_show'>\n  <div class='assignment-title'>\n    <div class='title-content'>\n      <div style='margin-top: 2rem'>\n        <h1 class=\"title\">\n          {}\n        </h1>\n      </div>\n    </div>\n    <div class='assignment-buttons'>\n      <span style=\"display: inline-block\">\n        \n\n{}      </span>\n    </div>\n  </div>\n",
            esc(p.title),
            p.mark_done.map(|m| mark_as_done_html(l, cid, m)).unwrap_or_default()
        ));
        if let Some(o) = &p.overview {
            let overview = super::template("student_overview.html").render(minijinja::context! {
                locale => l,
                due_date_display => o.due.as_ref().map(|v| &v.0),
                due_time_display => o.due.as_ref().map(|v| &v.1),
                restrict_quantitative_data => o.points.is_none(),
                points_display => &o.points,
                expects_submission_or_external => true,
                submitting_display => &o.submitting,
                current_attempts => o.attempts.map(|v| v.0),
                allowed_attempts => o.attempts.map(|v| v.1),
                available_display => o.available.as_ref().map(|v| &v.0),
                available_duration => o.available.as_ref().and_then(|v| v.1.as_ref()),
            }).map_err(|e| Fallback::template_error("student_overview", &e))?;
            html.push_str(&overview);
            html.push('\n');
        }
        html.push_str("</div>\n");
        if !p.description.trim().is_empty() {
            html.push_str(&format!(
                "  <div class=\"description user_content\" style=\"margin: 20px\">\n    {}\n  </div>\n",
                p.description
            ));
        }
    }
    html.push_str(&launch.html);
    if !in_rce {
        if p.can_update && !p.quiz_lti && p.rubrics.enhanced {
            html.push_str("<div id=\"enhanced-rubric-assignment-edit-mount-point\"></div>\n");
            if p.rubrics.show_external_tools {
                html.push_str("<div id=\"assignment_external_tools\"></div>\n");
            }
        } else if p.can_update && !p.quiz_lti {
            let hidden = if p.rubrics.active { "display: none;" } else { "" };
            html.push_str(&format!(
                "    <div class=\"content-box\" id=\"assignment-rubric-section\">\n      <a\n        href=\"/courses/{cid}/rubrics\"\n        class=\"add_rubric_link Button icon-plus\"\n        style=\"{hidden}\"\n      >\n        <span aria-hidden=\"true\">{}</span>\n        <span class=\"screenreader-only\">{}</span>\n      </a>\n    </div>\n",
                esc(&crate::i18n::t(l, "lti.lti_message.links.add_rubric", "Rubric", &[])), tr("Add Rubric"),
            ));
        }
        html.push_str("<!--Show partial rubrics ERB if enhanced_rubrics_assignments is not enabled or in Student View-->\n");
        if let Some(component) = &p.rubrics.component {
            html.push_str(component);
        }
        if p.rubrics.self_assessment {
            html.push_str("<div id=\"enhanced-rubric-self-assessment-edit\"></div>");
        }
        html.push('\n');
    }
    let mut js_bundles = vec!["external_tools_show"];
    if !in_rce && !launch.new_tab {
        js_bundles.push("external_tool_redirect");
    }
    if !in_rce && p.sidebar.as_ref().is_some_and(|(_, progress)| *progress) {
        js_bundles.push("progress_pill");
    }
    if !in_rce && (!p.rubrics.enhanced || p.rubrics.component.is_some()) {
        js_bundles.push("edit_rubric");
    }
    let mut css_bundles = Vec::new();
    if prepend {
        css_bundles.push("assignments");
    }
    if !in_rce && p.rubrics.component.is_some() {
        css_bundles.push("learning_outcomes");
        if p.can_update {
            css_bundles.push("side_tabs_table");
        }
    }
    // `context_modules/_tool_sequence_footer`: `shared/_sequence_footer` for `@module_tag`
    if append && let Some(tag_id) = module_tag_id {
        html.push_str(&format!(
            "  <div id=\"sequence_footer\" data-course-id=\"{cid}\" data-asset-id=\"{tag_id}\" data-asset-type=\"ModuleItem\"></div>\n"
        ));
    }
    if !in_rce {
        html.push_str("<div id=\"module_sequence_footer\"></div>\n");
    }
    // `context_modules/_tool_sequence_footer`'s right side
    let mut right = p.sidebar.map(|(html, _)| html).unwrap_or_default();
    if append && p.can_edit_assignments {
        let return_to = form_urlencoded::byte_serialize(req_url(req, base).as_bytes()).collect::<String>();
        right.push_str(&format!(
            "      <a href=\"/courses/{cid}/assignments/{}/edit?return_to={return_to}\" class=\"btn button-sidebar-wide\">\n        <i class=\"icon-edit\"></i>\n        {}\n      </a>\n",
            p.assignment_id, esc(&crate::i18n::t(l, "context_modules.tool_sequence_footer.edit_assignment_settings", "Edit Assignment Settings", &[]))
        ));
    }
    if append && p.can_view_sg_link {
        right.push_str("      <div id=\"student_group_filter_container\"></div>\n      <div id=\"speed_grader_link_container\"></div>\n");
    }

    let student_view_button = (!p.borderless && !p.rubrics.hide_student_view && ctx.can("use_student_view")).then(|| format!("/courses/{cid}/student_view/1"));
    if append {
        js_bundles.push("module_sequence_footer");
    }
    let body_class = match display {
        "in_rce" | "borderless" => None,
        "full_width" => Some("full-width ic-no-flex-layout ic-full-screen-lti-tool"),
        "full_width_in_context" | "in_nav_context" => Some("full-width"),
        "full_width_with_nav" => Some("full-width ic-full-screen-lti-tool ic-full-width-with-nav"),
        _ => Some("ic-framed-lti-tool"),
    };
    let mut page = ctx.page_k5_mode(
        shell,
        Page {
            title: (!in_rce).then(|| p.title.to_string()),
            js_bundles,
            css_bundles,
            borderless_lti: display == "borderless",
            in_rce_lti: in_rce,
            body_classes: body_class.into_iter().collect(),
            env,
            crumbs: vec![
                Crumb::link(crate::i18n::t(l, "crumbs.assignments", "Assignments", &[]), format!("/courses/{cid}/assignments")),
                Crumb::link(p.title.to_string(), format!("{base}/courses/{cid}/assignments/{}", p.assignment_id)),
                Crumb { name: p.title.to_string(), url: None },
            ],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content: html,
            right_side: (!in_rce && !right.is_empty()).then_some(right),
            student_view_button,
            ..Page::default()
        },
    );
    match display {
        "in_rce" => page.css_bundles.insert(0, "external_tool_full_width"),
        "full_width" => {
            page.tabs = None;
            page.crumbs.clear();
            page.css_bundles.insert(0, "external_tool_full_width");
        }
        "full_width_in_context" | "in_nav_context" => page.css_bundles.insert(0, "external_tool_full_width_in_context"),
        "full_width_with_nav" => page.css_bundles.insert(0, "external_tool_full_width_with_nav"),
        _ => {}
    }
    page::render(req, shell, page).await
}

/// `request.url`
fn req_url(req: &Req, base: &str) -> String {
    format!("{base}{}", req.fullpath)
}

pub(super) struct ToolRubrics {
    enhanced: bool,
    active: bool,
    component: Option<String>,
    show_external_tools: bool,
    self_assessment: bool,
    hide_student_view: bool,
}

/// AssignmentsController#show sets the rubric environment before the launch.
/// The framed view keeps the legacy component for students even when the
/// enhanced editor is enabled for instructors.
#[allow(clippy::too_many_arguments)]
pub(super) async fn rubrics(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    fenv: &canvas_flags::Env<'_>,
    course: &canvas_flags::Target,
    root: &canvas_flags::Target,
    site: &canvas_flags::Target,
    assignment: &super::adb::Assignment,
    active: Option<&super::super::rubric_views::ActiveRubricCtx>,
    can_update: bool,
    a2: bool,
    quiz: bool,
    in_module: bool,
    rqd: bool,
    submission: Option<&super::store::StudentSubmissionPageRow>,
    env: &mut Map<String, Value>,
) -> Result<ToolRubrics, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let admin = ctx.can("read_as_admin");
    let enabled = fenv.feature_enabled(course, "enhanced_rubrics").await?;
    let enhanced = enabled && fenv.feature_enabled(site, "enhanced_rubrics_assignments").await?;
    let self_assessment = enabled && a2 && fenv.feature_enabled(root, "rubric_self_assessment").await?;
    env.insert("PERMISSIONS".into(), json!({ "manage_rubrics": can_update }));
    if enhanced {
        env.insert("ASSIGNMENT_ID".into(), json!(assignment.id));
        super::super::rubric_views::insert_enhanced_rubrics_env(
            env, pool, assignment, active, req.ctx.clock.now_naive(),
            fenv.feature_enabled(root, "ai_rubrics").await?, self_assessment,
        ).await?;
    }
    let before_results = submission.is_some_and(|s| s.submission_type.is_some())
        && fenv.feature_enabled(root, "lti_before_assignment_results").await?;
    let component = if !quiz && (!enhanced || !admin) {
        let student = super::store::user_has_active_student_enrollment(pool, assignment.context_id, shell.user.id).await?;
        Some(super::legacy_rubrics(
            pool, shell, fenv, root, assignment.context_id, assignment, active,
            can_update, rqd, student, in_module, a2 && !admin, before_results,
        ).await?)
    } else {
        None
    };
    Ok(ToolRubrics {
        enhanced,
        active: active.is_some(),
        component,
        show_external_tools: !before_results,
        self_assessment: !enhanced && admin && self_assessment,
        hide_student_view: quiz && fenv.feature_enabled(site, "new_quizzes_navigation_updates").await?,
    })
}

/// `@external_tools` (`homework_submission` placement) for the submit form:
/// its tab and pane per tool, and `EXTERNAL_TOOLS`
/// (`external_tools_json(@external_tools, @context, @current_user, session)`).
pub(super) async fn homework_tools(
    req: &Req,
    shell: &Shell,
    account_id: i64,
    root_account_id: i64,
    display: &[Value],
) -> Result<(Vec<Value>, Value), Fallback> {
    if display.is_empty() {
        return Ok((vec![], json!([])));
    }
    let pool = req.ctx.app.db.default_pool();
    let ids: Vec<i64> = display.iter().filter_map(|h| h.get("id").and_then(Value::as_i64)).collect();
    let mut rows = canvas_db::lti_rows::find_external_tools_by_ids(pool, &ids).await?;
    rows.sort_by_key(|r| ids.iter().position(|&i| i == r.id));
    // the hashes come from these rows; one deleted since is dropped from both
    let display: Vec<&Value> = display
        .iter()
        .filter(|h| h.get("id").and_then(Value::as_i64).is_some_and(|id| rows.iter().any(|r| r.id == id)))
        .collect();
    let tabs = rows
        .iter()
        .zip(display)
        .map(|(t, h)| json!({ "id": t.id, "name": t.name, "label": h.get("title").cloned().unwrap_or(Value::Null) }))
        .collect();
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: crate::api::Encoding::default(),
        origin: shell.base_url.clone(),
    };
    let e = crate::routes::lti::Env::new(&call).await?;
    let mut placements: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
    for (tid, p) in canvas_db::lti_rows::placements_for_tools(pool, &ids).await? {
        placements.entry(tid).or_default().push(p);
    }
    let json = crate::routes::lti::serialize_tools(&e, &rows, &placements, account_id, root_account_id).await?;
    Ok((tabs, Value::Array(json)))
}

/// `@assignment.quiz_lti?`: the tag's content is the `Quizzes 2` tool.
pub(super) async fn quiz_lti(
    req: &Req,
    tag: Option<&canvas_db::serializer_assignment_rows::ExternalToolTag>,
) -> Result<bool, Fallback> {
    let Some(tool_id) = tag.filter(|t| t.content_type.as_deref() == Some("ContextExternalTool")).and_then(|t| t.content_id) else {
        return Ok(false);
    };
    let pool = req.ctx.app.db.default_pool();
    Ok(canvas_db::lti_rows::find_external_tool(pool, tool_id)
        .await?
        .is_some_and(|t| t.tool_id.as_deref() == Some("Quizzes 2")))
}

/// `ApplicationController#set_return_url` for a `quiz_lti?` assignment:
/// the page the referer names, else `None` (the `external_tool_redirect`
/// success url).
pub(super) async fn quiz_return_url(
    shell: &Shell,
    fenv: &canvas_flags::Env<'_>,
    root_target: &canvas_flags::Target,
    course_id: i64,
    referer: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let Some(r) = referer.filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    let url = |seg: &str| Some(format!("{}/courses/{course_id}{seg}", shell.base_url));
    let quiz_ref = r.contains("assignments/new") || courses_then(r, false, |rest| rest.starts_with("/quizzes")) || courses_any_then(r, "?quiz_lti");
    if quiz_ref {
        if fenv.feature_enabled(root_target, "newquizzes_on_quiz_page").await? {
            return Ok(url("/quizzes"));
        }
    }
    if courses_then(r, true, |rest| rest.starts_with("/gradebook")) {
        return Ok(url("/gradebook"));
    }
    if courses_then(r, true, str::is_empty) {
        return Ok(url(""));
    }
    if courses_then(r, false, |rest| rest.starts_with("/modules")) || courses_any_then(r, "?module_item_id=") {
        return Ok(url("/modules"));
    }
    if r.find("/courses/").is_some_and(|i| r[i + 9..].contains("?quiz_lti")) {
        return Ok(url("/quizzes"));
    }
    if courses_then(r, false, |rest| rest.starts_with("/assignments")) {
        return Ok(url("/assignments"));
    }
    Ok(None)
}

/// `ref =~ %r{courses/\d+<rest>}`: some `courses/` followed by digits whose
/// remainder satisfies `rest` (`i`: case-insensitive).
fn courses_then(r: &str, ci: bool, rest: impl Fn(&str) -> bool) -> bool {
    let hay = if ci { r.to_ascii_lowercase() } else { r.to_string() };
    hay.match_indices("courses/").any(|(i, m)| {
        let after = &hay[i + m.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest(&after[digits..])
    })
}

/// `ref =~ %r{courses/.*<needle>}`
fn courses_any_then(r: &str, needle: &str) -> bool {
    r.find("courses/").is_some_and(|i| r[i + 8..].contains(needle))
}

/// `shared/_mark_as_done` for a `has_requirement?` presenter.
fn mark_as_done_html(l: &str, course_id: i64, (item_id, module_id, checked): (i64, i64, bool)) -> String {
    let on = |a: &'static str, b: &'static str| if checked { a } else { b };
    format!(
        "  <span id=\"mark-as-done-container\">\n    <button id=\"mark-as-done-checkbox\" class=\"btn {}\"\n         data-url=\"/api/v1/courses/{course_id}/modules/{module_id}/items/{item_id}/done\" data-is-checked=\"{checked}\">\n      <i class=\"{}\"> </i>\n      <span class=\"mark-done-labels\">\n        <span class=\"{}\">{}</span>\n        <span class=\"{}\">{}</span>\n      </span>\n    </button>\n  </span>\n",
        on("btn-success", ""),
        on("icon-complete", "icon-empty"),
        on("visible", ""),
        esc(&crate::i18n::t_inferred(l, "Done", &[])),
        on("", "visible"),
        esc(&crate::i18n::t_inferred(l, "Mark as done", &[])),
    )
}
