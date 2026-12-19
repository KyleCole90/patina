//! `GET /courses/:course_id/course_pacing` (`CoursePacesController#index` HTML).

use std::collections::HashMap;

use axum::response::Response;
use canvas_db::assignments_store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows;
use canvas_db::pacing_rows::{self as db, CoursePaceRow};
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, View};
use serde_json::{Map, Value, json};

use super::presenter::{
    CourseDateRange, PaceModel, PaceZones, TagBundle, applied_pace_json, blackout_date_json, calendar_event_json,
    course_pace_json, fmt_opt_time, pace_context_json,
};
use super::{GRANULAR_MANAGE_COURSE_CONTENT, resolve_load_and_run_progress};
use crate::api::Fallback;
use crate::page::env_helpers::{ConditionalReleaseOpts, insert_conditional_release_js_env};
use crate::page::rce::{ToolContext, external_tools_display_hashes};
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn course_pacing_page(
    mut req: Req,
    raw_course: String,
    parts: axum::http::request::Parts,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let headers = parts.headers.clone();
    // require_user (a logged-out viewer falls back here), then require_context
    let shell = Shell::load(&req).await?;
    if let Some(res) = context_param_page(&req, &shell, &parts).await? {
        return Ok(res);
    }
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let extra_rights: &[&'static str] = &[
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_assignments_add",
        "manage_assignments_edit",
        "manage_assignments_delete",
        "manage_grades",
        "read_grades",
        "manage",
        "moderate_forum",
        "read_as_admin",
    ];
    let ctx = CourseShell::load(&req, &shell, course_id, extra_rights).await?;
    let pool = req.ctx.app.db.default_pool();

    let course = db::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = Settings::parse(course.settings.as_deref());
    if !settings.truthy("enable_course_paces") {
        // `require_feature_flag`: `not_found`
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    }
    if !GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|r| ctx.can(r)) {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    }
    let blueprint = db::blueprint_status(pool, course_id).await?;

    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let (gp_group, gp_rows) =
        gradebook_rows::course_grading_periods(pool, course_id, course.enrollment_term_id).await?;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course.account_id).await?;

    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course.account_id))
        .await?;

    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let post_to_sis = post_grades_flag || assignments_store::has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let discussion_checkpoints = fenv.feature_enabled(&account_target, "discussion_checkpoints").await?;
    let peer_review_a2 = ctx.can("participate_as_student")
        && fenv.feature_enabled(&course_target, "assignments_2_student").await?;
    let peer_review_alloc = fenv.feature_enabled(&course_target, "peer_review_allocation_and_grading").await?;
    let skip_selected_days = shell.flag(Owner::Root, "course_paces_skip_selected_days");
    let mastery_paths = shell.flag(Owner::Root, "course_pace_pacing_with_mastery_paths");

    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;

    // 1. Load primary pace or build unsaved default pace
    let all_paces = db::course_paces_not_deleted(pool, course_id).await?;
    let primary_row = all_paces
        .iter()
        .find(|p| p.course_section_id.is_none() && p.user_id.is_none())
        .cloned();
    let pace_model = match &primary_row {
        Some(row) => {
            let items = db::pace_module_items(pool, row.id).await?;
            PaceModel::from_row(row, items)
        }
        None => {
            let tags = db::course_context_module_tags(pool, course_id).await?;
            let order: Vec<i64> = tags.iter().map(|t| t.id).collect();
            let bundle = TagBundle::load(pool, tags).await?;
            let assignable: Vec<i64> = order
                .into_iter()
                .filter(|id| bundle.assignment_ids.contains_key(id))
                .collect();
            PaceModel::new_unsaved(course_id, None, None, assignable)
        }
    };

    let progress = match primary_row.as_ref() {
        Some(p) => resolve_load_and_run_progress(pool, p.id, &shell.base_url, now).await?,
        None => None,
    };

    // 2. Load COURSE JSON via canvas_serializers
    let need = Need {
        course: Some(course_id),
        course_json: vec![course_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, shell.root.id).await?;
    let mut gscope = rows.policy_scope(Some(me), shell.root.id);
    gscope.accounts.extend([AccountId(shell.site_admin), AccountId(shell.root.id)]);
    let mut facts = load_groups(pool, &gscope).await?;
    let assignment_ids = db::course_assignment_ids(pool, course_id).await?;
    if !assignment_ids.is_empty() {
        load_coursework(pool, &mut facts, &CourseworkScope { assignments: assignment_ids.clone(), ..Default::default() })
            .await?;
    }
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let (course_json_map, by_assignment_id) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View {
                p: &p,
                rows: &rows,
                viewer: Some(me),
                domain_root: shell.root.id,
                origin: &shell.base_url,
            };
            let cj = v.course_json(&CourseArgs {
                course: course_id,
                includes: &[],
                enrollments: None,
                prefer_friendly_name: false,
            });
            let mut by_a = Map::new();
            for &aid in &assignment_ids {
                if let Some(a) = facts.coursework.assignments.get(&aid) {
                    let mut m = Map::new();
                    m.insert("update".into(), json!(p.grants(a, Some(UserId(me)), "update")));
                    m.insert("delete".into(), json!(p.grants(a, Some(UserId(me)), "delete")));
                    m.insert("manage_assign_to".into(), json!(p.grants(a, Some(UserId(me)), "manage_assign_to")));
                    by_a.insert(aid.to_string(), Value::Object(m));
                }
            }
            (cj, by_a)
        })
        .await?;
    let mut course_json_obj = course_json_map?;
    // In test mode, Rails sets Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
    if req.ctx.app.test_mode
        && course.time_zone.is_none()
        && chain.last().and_then(|a| a.default_time_zone.as_deref()).is_none()
    {
        course_json_obj.insert("time_zone".into(), json!("Etc/UTC"));
    }

    // 3. Build `set_js_assignment_data` ENV + prefetch_xhr
    let mut permissions = Map::new();
    permissions.insert("manage_assignments_add".into(), json!(ctx.can("manage_assignments_add")));
    permissions.insert("manage_assignments_edit".into(), json!(ctx.can("manage_assignments_edit")));
    permissions.insert("manage_assignments_delete".into(), json!(ctx.can("manage_assignments_delete")));
    permissions.insert("manage_grades".into(), json!(ctx.can("manage_grades")));
    permissions.insert("read_grades".into(), json!(ctx.can("read_grades")));
    permissions.insert("manage".into(), json!(ctx.can("manage_assignments_edit")));
    permissions.insert("moderate_forum".into(), json!(ctx.can("moderate_forum")));
    permissions.insert("manage_course".into(), json!(ctx.can("manage")));
    permissions.insert("by_assignment_id".into(), Value::Object(by_assignment_id));

    let (has_been_observer, observed_student_ids) = db::observer_info(pool, course_id, me).await?;
    let can_manage_assignments = ctx.can("manage_assignments_edit");
    let prefetch_url = build_assignment_groups_prefetch_url(
        &shell.base_url,
        course_id,
        discussion_checkpoints,
        can_manage_assignments,
        has_been_observer,
        peer_review_a2,
        peer_review_alloc,
    );
    let prefetches = build_prefetch_script("assignment_groups_url", &prefetch_url);

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let assignment_menu_tools =
        external_tools_display_hashes(pool, &shell.base_url, "assignment_menu", tool_ctx, &account_ids, &[], can_right).await?;
    let assignment_index_menu_tools =
        external_tools_display_hashes(pool, &shell.base_url, "assignment_index_menu", tool_ctx, &account_ids, &[], can_right).await?;
    let assignment_group_menu_tools =
        external_tools_display_hashes(pool, &shell.base_url, "assignment_group_menu", tool_ctx, &account_ids, &[], can_right).await?;
    let discussion_topic_menu_tools =
        external_tools_display_hashes(pool, &shell.base_url, "discussion_topic_menu", tool_ctx, &account_ids, &[], can_right).await?;
    let quiz_menu_tools =
        external_tools_display_hashes(pool, &shell.base_url, "quiz_menu", tool_ctx, &account_ids, &[], can_right).await?;

    let date_range = CourseDateRange::compute(&course, &term).to_json();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id.to_string()));
    env.insert(
        "URLS".into(),
        json!({
            "new_assignment_url": format!("{}/courses/{course_id}/assignments/new", shell.base_url),
            "new_quiz_url": format!("/courses/{course_id}/quizzes/new"),
            "course_url": format!("{}/api/v1/courses/{course_id}", shell.base_url),
            "sort_url": format!("{}/courses/{course_id}/assignment_groups/reorder", shell.base_url),
            "assignment_sort_base_url": format!("{}/courses/{course_id}/assignment_groups", shell.base_url),
            "context_modules_url": format!("/api/v1/courses/{course_id}/modules"),
            "course_student_submissions_url": format!("{}/api/v1/courses/{course_id}/students/submissions", shell.base_url),
        }),
    );
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    env.insert("PERMISSIONS".into(), Value::Object(permissions));
    env.insert("HAS_GRADING_PERIODS".into(), json!(!gp_rows.is_empty()));
    env.insert("VALID_DATE_RANGE".into(), date_range.clone());
    env.insert("assignment_menu_tools".into(), Value::Array(assignment_menu_tools));
    env.insert("assignment_index_menu_tools".into(), Value::Array(assignment_index_menu_tools));
    env.insert("assignment_group_menu_tools".into(), Value::Array(assignment_group_menu_tools));
    env.insert("discussion_topic_menu_tools".into(), Value::Array(discussion_topic_menu_tools));
    env.insert("quiz_menu_tools".into(), Value::Array(quiz_menu_tools));
    env.insert("current_user_has_been_observer_in_this_course".into(), json!(has_been_observer));
    env.insert("observed_student_ids".into(), json!(observed_student_ids));
    env.insert(
        "apply_assignment_group_weights".into(),
        json!(course.group_weighting_scheme.as_deref() == Some("percent")),
    );
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(discussion_checkpoints));

    let can_read_or_manage_assignments = ctx.can("read")
        || ctx.can("manage_assignments_add")
        || ctx.can("manage_assignments_edit")
        || ctx.can("manage_assignments_delete");
    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts { active_rules_at: Some(req.ctx.clock.now_naive()), can_read_or_manage_assignments },
    )
    .await?;
    if !gp_rows.is_empty() {
        let (periods, _) = crate::routes::gradebook::build_grading_periods_json(
            pool,
            &fenv,
            &shell,
            &ctx,
            gp_group.as_ref(),
            &gp_rows,
            now,
        )
        .await?;
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }

    // 4. Load blackout dates, calendar event blackout dates, enrollments, sections, paces_publishing
    let blackout_dates: Vec<Value> = db::course_blackout_dates(pool, course_id)
        .await?
        .iter()
        .map(blackout_date_json)
        .collect();
    let mut context_codes: Vec<String> = account_ids.iter().map(|id| format!("account_{id}")).collect();
    context_codes.push(format!("course_{course_id}"));
    let cal_blackout_dates: Vec<Value> = db::calendar_event_blackout_dates(pool, &context_codes)
        .await?
        .iter()
        .map(calendar_event_json)
        .collect();

    let raw_enrollments = db::index_student_enrollments(pool, course_id).await?;
    let mut enrollments_map = Map::new();
    for e in &raw_enrollments {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(e.id));
        obj.insert("user_id".into(), json!(e.user_id));
        obj.insert("course_id".into(), json!(e.course_id));
        obj.insert("section_id".into(), json!(e.course_section_id));
        obj.insert("full_name".into(), json!(e.user_name));
        obj.insert("sortable_name".into(), json!(e.user_sortable_name));
        obj.insert("start_at".into(), fmt_opt_time(e.start_at));
        obj.insert("avatar_url".into(), json!(e.avatar_image_url));
        enrollments_map.insert(e.id.to_string(), Value::Object(obj));
    }

    let raw_sections = db::active_course_sections(pool, course_id).await?;
    let mut sections_map = Map::new();
    for s in &raw_sections {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(s.id));
        obj.insert("course_id".into(), json!(s.course_id));
        obj.insert("name".into(), json!(s.name));
        obj.insert("start_at".into(), fmt_opt_time(s.start_at));
        obj.insert("end_at".into(), fmt_opt_time(s.end_at));
        sections_map.insert(s.id.to_string(), Value::Object(obj));
    }

    let zones = PaceZones::load(&req.ctx, &course).await?;
    let pace_json = course_pace_json(
        &req.ctx,
        pool,
        &pace_model,
        &course,
        &term,
        &all_paces,
        skip_selected_days,
        mastery_paths,
        &zones,
        now,
    )
    .await?;

    let paces_publishing = load_paces_publishing(pool, &course, &all_paces).await?;

    env.insert("BLACKOUT_DATES".into(), Value::Array(blackout_dates));
    env.insert("CALENDAR_EVENT_BLACKOUT_DATES".into(), Value::Array(cal_blackout_dates));
    env.insert("COURSE".into(), Value::Object(course_json_obj));
    env.insert("ENROLLMENTS".into(), Value::Object(enrollments_map));
    env.insert("SECTIONS".into(), Value::Object(sections_map));
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("COURSE_PACE_ID".into(), json!(pace_model.id));
    env.insert("COURSE_PACE".into(), pace_json);
    env.insert("COURSE_PACE_PROGRESS".into(), progress.unwrap_or(Value::Null));
    env.insert("VALID_DATE_RANGE".into(), date_range);
    let master_course_data =
        master_course_data(pool, &ctx, course_id, blueprint, primary_row.as_ref()).await?;
    env.insert("MASTER_COURSE_DATA".into(), master_course_data);
    let is_masquerading = match req
        .ctx
        .login
        .as_ref()
        .and_then(|l| l.real.as_ref().map(|r| r.user.id != l.user.id))
    {
        Some(b) => Value::Bool(b),
        None => Value::Null,
    };
    env.insert("IS_MASQUERADING".into(), is_masquerading);
    env.insert("PACES_PUBLISHING".into(), Value::Array(paces_publishing));
    env.insert("CONTEXT_URL_ROOT".into(), json!(format!("/courses/{course_id}")));

    let l = shell.locale.as_str();
    let pacing_label = crate::i18n::t_inferred(l, "Course Pacing", &[]);
    let page = ctx.page(Page {
        title: Some(pacing_label.clone()),
        js_bundles: vec!["course_paces"],
        css_bundles: vec!["course_paces"],
        env,
        crumbs: vec![Crumb::text(pacing_label)],
        active_tab: Some("course_paces".into()),
        context_in_env: true,
        content: r#"<div id="course_paces"></div>"#.into(),
        prefetches,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `CoursePacesController#paces_publishing`: it destroys the pending
/// progress of an active pace whose context is gone.
pub(super) async fn load_paces_publishing(
    pool: &canvas_db::PgPool,
    course: &db::CourseRow,
    all_paces: &[CoursePaceRow],
) -> Result<Vec<Value>, Fallback> {
    let pace_ids: Vec<i64> = all_paces.iter().map(|p| p.id).collect();
    let pending = db::pending_publish_progresses(pool, &pace_ids).await?;
    if pending.is_empty() {
        return Ok(vec![]);
    }
    let paces_by_id: HashMap<i64, &CoursePaceRow> = all_paces.iter().map(|p| (p.id, p)).collect();
    let duration_sums: HashMap<i64, i64> = db::pace_duration_sums(pool, &pace_ids).await?.into_iter().collect();

    let mut sec_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.course_section_id).collect();
    sec_ids.sort_unstable();
    sec_ids.dedup();
    let sections_by_id: HashMap<i64, db::SectionRow> =
        db::find_sections(pool, &sec_ids).await?.into_iter().map(|s| (s.id, s)).collect();
    let sec_names: HashMap<i64, String> = sections_by_id.iter().map(|(&id, s)| (id, s.name.clone())).collect();
    let mut user_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.user_id).collect();
    user_ids.sort_unstable();
    user_ids.dedup();
    let user_names: HashMap<i64, Option<String>> = db::user_names(pool, &user_ids).await?.into_iter().collect();

    let mut out = Vec::new();
    for prog in pending {
        let Some(pace) = paces_by_id.get(&prog.context_id).copied() else {
            continue;
        };
        if pace.workflow_state != "active" {
            continue;
        }
        let pc_json = if let Some(sid) = pace.course_section_id {
            let Some(sec) = sections_by_id.get(&sid) else {
                db::delete_progress(pool, prog.id).await?;
                continue;
            };
            let counts: HashMap<i64, i64> = db::section_student_enrollments_counts(pool, &[sid]).await?.into_iter().collect();
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            pace_context_json(
                Some(&sec.name),
                "CourseSection",
                sec.id,
                None,
                Some(counts.get(&sid).copied().unwrap_or(0)),
                Some(applied),
                None,
            )
        } else if let Some(uid) = pace.user_id {
            let Some(enr) = db::latest_active_student_enrollment(pool, course.id, uid).await? else {
                db::delete_progress(pool, prog.id).await?;
                continue;
            };
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            let name = user_names.get(&uid).and_then(|n| n.as_deref());
            pace_context_json(
                name,
                "StudentEnrollment",
                enr.id,
                None,
                None,
                Some(applied),
                Some(true),
            )
        } else {
            let sec_count = db::all_sections_count(pool, course.id).await?;
            let stu_count = db::course_student_enrollments_count(pool, course.id).await?;
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            pace_context_json(
                course.name.as_deref(),
                "Course",
                course.id,
                Some(sec_count),
                Some(stu_count),
                Some(applied),
                None,
            )
        };
        let mut entry = Map::new();
        entry.insert("pace_context".into(), pc_json);
        entry.insert("progress_context_id".into(), json!(prog.context_id));
        out.push(Value::Object(entry));
    }
    Ok(out)
}

fn build_assignment_groups_prefetch_url(
    base_url: &str,
    course_id: i64,
    checkpoints: bool,
    manage: bool,
    observer: bool,
    peer_reviews_a2: bool,
    peer_review_alloc: bool,
) -> String {
    let mut includes = vec!["assignments", "discussion_topic"];
    if checkpoints {
        includes.push("checkpoints");
    }
    if manage || observer {
        includes.push("all_dates");
    }
    if manage {
        includes.push("module_ids");
    }
    if peer_reviews_a2 {
        includes.push("assessment_requests");
    }
    if peer_review_alloc {
        includes.push("peer_review");
    }
    // Rails `to_query` sorts keys alphabetically:
    // exclude_assignment_submission_types[], exclude_response_fields[], include[], override_assignment_dates, per_page
    let mut parts = vec![
        "exclude_assignment_submission_types%5B%5D=wiki_page".to_string(),
        "exclude_response_fields%5B%5D=description".to_string(),
        "exclude_response_fields%5B%5D=rubric".to_string(),
    ];
    for inc in includes {
        parts.push(format!("include%5B%5D={inc}"));
    }
    parts.push(format!("override_assignment_dates={}", !manage));
    parts.push("per_page=50".to_string());
    format!("{base_url}/api/v1/courses/{course_id}/assignment_groups?{}", parts.join("&"))
}

fn build_prefetch_script(id: &str, url: &str) -> String {
    let id_json = serde_json::to_string(id).expect("string");
    let url_json = serde_json::to_string(url)
        .expect("string")
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let opts_json = r#"{"credentials":"same-origin","headers":{"Accept":"application/json+canvas-string-ids, application/json","X-Requested-With":"XMLHttpRequest"}}"#;
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{id_json}] = fetch({url_json}, {opts_json})\n//]]>\n</script>"
    )
}

/// `setup_master_course_restrictions([@course_pace], @context)` and
/// `@course_pace.master_course_api_restriction_data(status)` (plus
/// `default_restrictions` on the master side).
async fn master_course_data(
    pool: &canvas_db::PgPool,
    ctx: &CourseShell,
    course_id: i64,
    (is_master, is_child): (bool, bool),
    pace: Option<&CoursePaceRow>,
) -> Result<Value, Fallback> {
    if !(is_master || is_child) || !ctx.can("read_as_admin") {
        return Ok(Value::Null);
    }
    let status = if is_master {
        canvas_db::master_courses::BlueprintStatus::Master
    } else {
        canvas_db::master_courses::BlueprintStatus::Child
    };
    let Some(p) = pace else {
        let mut hash = Map::new();
        if is_master {
            if let Some(tpl) = canvas_db::master_courses::full_template_for(pool, course_id).await? {
                let defaults = tpl.default_restrictions_for("CoursePace");
                hash.insert("is_master_course_master_content".into(), json!(true));
                hash.insert("restricted_by_master_course".into(), json!(false));
                hash.insert(
                    "default_restrictions".into(),
                    Value::Object(crate::master_courses::restrictions_to_json(&defaults)),
                );
            }
        }
        return Ok(Value::Object(hash));
    };
    let mut hash = crate::master_courses::load_api_restriction_data(
        pool,
        course_id,
        status,
        "CoursePace",
        p.id,
        p.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
    )
    .await?;
    if is_master {
        if let Some(tpl) = canvas_db::master_courses::full_template_for(pool, course_id).await? {
            let defaults = tpl.default_restrictions_for("CoursePace");
            hash.insert(
                "default_restrictions".into(),
                Value::Object(crate::master_courses::restrictions_to_json(&defaults)),
            );
        }
    }
    Ok(Value::Object(hash))
}

/// `load_context` with an `enrollment_id` or `course_section_id`: `@context`
/// is that row, which the index page can't take.
/// - an enrollment has no `account`, so `load_calendar_event_blackout_dates`
///   raises, and the 500 page raises again on `@context.name`;
/// - a section's crumb raises `UrlGenerationError` in any layout: the 404
///   of an unpaced course, or the 500 after `index` calls
///   `@context.context_module_tags`. Only the 401 page renders.
async fn context_param_page(
    req: &Req,
    shell: &Shell,
    parts: &axum::http::request::Parts,
) -> Result<Option<Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let raw_enrollment = req.params.get("enrollment_id").map(str::to_string);
    let raw_section = req.params.get("course_section_id").map(str::to_string);
    let not_found = || {
        if let Some(slot) = &req.ctx.page_view {
            slot.no_context();
        }
        Fallback::not_found_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() })
    };
    let xhr = page::error_pages::is_xhr(&parts.headers);
    if raw_enrollment.is_some() || raw_section.is_some() {
        // `load_context` skips `require_context`: no `@context_enrollment`
        req.ctx.skip_context_enrollment();
    }
    if let Some(raw) = raw_enrollment {
        let found = match crate::api::find::find_id(&raw)? {
            Some(id) => db::find_enrollment(pool, id).await?,
            None => None,
        };
        let Some(e) = found else { return Err(not_found()) };
        super::note_context(&req.ctx, &e.kind, e.id);
        let first = format!("undefined method 'account' for an instance of {}", e.kind);
        let err = Fallback::raised("NoMethodError", first.clone());
        if xhr {
            return Err(err);
        }
        let second = format!("undefined method 'name' for an instance of {} caused by {first}", e.kind);
        return page::error_pages::rescue_page_raised(&req.ctx, parts.clone(), "NoMethodError", &second).await.map(Some);
    }
    let Some(raw) = raw_section else { return Ok(None) };
    let found = match crate::api::find::find_id(&raw)? {
        Some(id) => db::find_section(pool, id).await?,
        None => None,
    };
    let Some(sec) = found else { return Err(not_found()) };
    let course = db::find_course(pool, sec.course_id).await?.ok_or_else(|| Fallback::nil_method("enable_course_paces"))?;
    let ctx = CourseShell::load(req, shell, course.id, GRANULAR_MANAGE_COURSE_CONTENT).await?;
    req.ctx.skip_context_enrollment();
    super::note_context(&req.ctx, "CourseSection", sec.id);
    let url_error = page::error_pages::section_url_error(pool, sec.id).await?;
    if !Settings::parse(course.settings.as_deref()).truthy("enable_course_paces") {
        // `require_feature_flag`'s `not_found`
        return page::error_pages::not_found_page_raised(&req.ctx, parts, &shell.default_host, "ActionController::UrlGenerationError", &url_error)
            .await
            .map(Some);
    }
    if !GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|r| ctx.can(r)) {
        let id = sec.id;
        // `@context` is set: the page has the no-access paragraph
        let wrap = Box::new(move |p| Page {
            js_env_from_view: true,
            context_asset: Some(format!("course_section_{id}")),
            context_in_env: true,
            ..p
        });
        return crate::routes::groups_collab::pages::unauthorized_page_body(
            req, shell, &parts.headers, wrap, None, None, false, true, None, false,
        )
        .await
        .map(Some);
    }
    let first = "undefined method 'context_module_tags' for an instance of CourseSection".to_string();
    let err = Fallback::raised("NoMethodError", first.clone());
    if xhr {
        return Err(err);
    }
    let second = format!("{url_error} caused by {first}");
    page::error_pages::rescue_page_raised(&req.ctx, parts.clone(), "ActionController::UrlGenerationError", &second)
        .await
        .map(Some)
}
