//! `GET /courses/:course_id/modules/items/:id` for a `ContextExternalTool`
//! tag: `content_tag_redirect`'s LTI 1.1 launch in `lti/framed_launch`,
//! with `context_modules/tool_sequence_footer` appended.

use axum::response::Response;
use canvas_db::modules_rows as mdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::json;

use super::super::{ModPerm, parse_id};
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page::nav::Crumb;
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::routes::lti::{TagFrame, TagLaunch, tag_launch};

const RIGHTS: &[&str] = &["read", "read_as_admin"];

pub(in crate::routes::modules) async fn external_tool_item_page(
    req: Req,
    raw_course: String,
    raw_id: String,
) -> Result<Response, Fallback> {
    let cid = crate::api::find::course_id_in(&req.ctx, &raw_course)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let tag_id = parse_id(&raw_id)?;
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let pool = req.ctx.app.db.default_pool();
    let ctx = CourseShell::load(&req, &shell, cid, RIGHTS).await?;
    // `authorized_action(@context, :read)`, then `find(params[:id])`
    let at = ErrorAt { login_no_store: true, ..ErrorAt::new("Course", cid, Some("modules")) };
    if !ctx.can("read") {
        return Err(Fallback::unauthorized_at(at));
    }
    let me = shell.user.id;
    let Some(tag) = mdb::content_tags_by_ids(pool, &[tag_id]).await?.into_iter().find(|t| {
        t.context_id == cid
            && t.context_type == "Course"
            && t.tag_type.as_deref() == Some("context_module")
            && !t.deleted()
            && t.content_type_str() == "ContextExternalTool"
    }) else {
        return Err(Fallback::not_found_at(at));
    };
    let cm_id = tag.context_module_id.ok_or_else(|| Fallback::nil_method("unpublished?"))?;
    let Some(cm) = mdb::context_modules_by_ids(pool, &[cm_id]).await?.into_iter().next() else {
        return Err(Fallback::nil_method("unpublished?"));
    };
    let Some(course) = mdb::find_course(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..Default::default()
    };
    let mut perm = ModPerm::load_ctx(&req.ctx, scope, None, &[cm.id], &[tag.id]).await?;
    let (can_view_unpub, module_admin) = perm
        .ask(|p| {
            (
                p.grants(p.context_module(cm.id), Some(UserId(me)), "view_unpublished_items"),
                p.grants(p.context_module(cm.id), Some(UserId(me)), "read_as_admin"),
            )
        })
        .await?;
    if (tag.unpublished() || cm.unpublished()) && !can_view_unpub {
        return Err(Fallback::unauthorized_at(at));
    }
    // `@progression = evaluate_for(user)`; `uncollapse!`.
    let now = req.ctx.clock.now_naive();
    if let Some(p) = super::super::progression::evaluate_for(pool, &mut perm, &course, &cm, me, now).await? {
        if p.collapsed == Some(true) {
            // write-safety: Rails' uncollapse! finds it uncollapsed
            mdb::update_progression_collapsed(pool, p.id, false, now).await?;
        }
    }
    // `tag.locked_for?(@current_user)`: `context_modules/lock_explanation`
    let item = super::super::progression::ItemTag { tag_id: tag.id, context_module_id: cm.id, position: tag.position };
    let locked = if module_admin {
        false
    } else if !cm.active() || cm.unlock_at.is_some_and(|u| u > now.into()) {
        true
    } else {
        super::super::progression::gated_tag_locks(&req.ctx, cid, me, std::slice::from_ref(&item))
            .await?
            .get(&tag.id)
            .copied()
            .unwrap_or(false)
    };
    let title = tag.title.clone().unwrap_or_default();
    let footer = format!(
        "<div id=\"sequence_footer\" data-course-id=\"{cid}\" data-asset-id=\"{}\" data-asset-type=\"ModuleItem\"></div>\n",
        tag.id
    );
    if locked {
        return super::lock_explanation_page(&req, &shell, ctx, cid, &cm, tag.id, &title, &footer, now).await;
    }
    let Some(url) = tag.url.clone().filter(|u| !u.is_empty()) else {
        return super::super::redirect_302(&format!("{}/courses/{cid}/modules", shell.base_url), false);
    };
    let launch = tag_launch(
        &req,
        &shell,
        &TagLaunch {
            course_id: cid,
            tag_id: tag.id,
            url: &url,
            content_id: tag.content_id,
            new_tab: tag.new_tab == Some(true),
            title: &title,
            tab: "modules",
        },
        None,
        TagFrame::Display(req.params.get("display")),
    )
    .await?;
    // `tag.context_module_action(@current_user, :read)`
    super::super::progression::read_action(&req.ctx, cid, me, std::slice::from_ref(&item)).await.map_err(Fallback::after_write)?;
    let launch = match launch { Ok(form) => form, Err(redirect) => return Ok(redirect) };
    // `log_asset_access(@tool, "external_tools", "external_tools", overwrite: false)`
    let membership = canvas_db::courses_rows::first_course_enrollment_type(pool, cid, me).await?;
    let _ = canvas_db::courses_rows::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("context_external_tool_{}", launch.tool_id),
        "external_tools",
        "external_tools",
        membership.as_deref(),
        Some(&launch.tool_name),
        now,
    )
    .await;

    // `Lti::AppUtil.display_template(external_tool_redirect_display_type)`
    let display = launch.display_type.as_str();
    let in_rce = display == "in_rce";
    let mut content = launch.html.clone();
    if !in_rce {
        content.push_str("<!--Show partial rubrics ERB if enhanced_rubrics_assignments is not enabled or in Student View-->\n");
        // `render_external_tool_append_template?`: `context_modules/tool_sequence_footer`
        if !matches!(display, "full_width" | "borderless" | "full_width_with_nav") {
            content.push_str(&footer);
        }
        content.push_str("<div id=\"module_sequence_footer\"></div>\n");
    }
    let mut env = serde_json::Map::new();
    if !launch.new_tab {
        env.insert("redirect_return_success_url".into(), json!(launch.success_url));
        env.insert("redirect_return_cancel_url".into(), json!(launch.success_url));
    }
    env.insert("LTI_TOOL_FORM_ID".into(), json!(launch.tool_form_id));
    if let Some(delay) = &launch.form_submit_delay {
        env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    // `in_rce_launch` renders `lti/_launch_iframe` without `_lti_message`
    let mut js_bundles = vec!["external_tools_show"];
    if !in_rce {
        if !launch.new_tab {
            js_bundles.push("external_tool_redirect");
        }
        js_bundles.push("edit_rubric");
        if !matches!(display, "full_width" | "borderless" | "full_width_with_nav") {
            js_bundles.push("module_sequence_footer");
        }
    }
    let body_class = match display {
        "in_rce" | "borderless" => None,
        "full_width" => Some("full-width ic-no-flex-layout ic-full-screen-lti-tool"),
        "full_width_in_context" | "in_nav_context" => Some("full-width"),
        "full_width_with_nav" => Some("full-width ic-full-screen-lti-tool ic-full-width-with-nav"),
        _ => Some("ic-framed-lti-tool"),
    };
    let mut page = ctx.page(Page {
        title: (!in_rce).then(|| title.clone()),
        js_bundles,
        body_classes: body_class.into_iter().collect(),
        env,
        crumbs: vec![
            Crumb::link("Modules", format!("/courses/{cid}/modules")),
            Crumb::link(cm.name.clone().unwrap_or_default(), format!("/courses/{cid}/modules/{}", cm.id)),
            Crumb::text(title),
        ],
        active_tab: Some("modules".into()),
        content,
        ..Page::default()
    });
    match display {
        "in_rce" => {
            page.in_rce_lti = true;
            page.css_bundles = vec!["external_tool_full_width"];
        }
        "borderless" => page.borderless_lti = true,
        "full_width" => {
            page.tabs = None;
            page.crumbs.clear();
            page.css_bundles.push("external_tool_full_width");
        }
        "full_width_in_context" | "in_nav_context" => {
            page.css_bundles.push("external_tool_full_width_in_context");
        }
        "full_width_with_nav" => {
            page.css_bundles.push("external_tool_full_width_with_nav");
        }
        _ => {}
    }
    page::render(&req, &shell, page).await
}
