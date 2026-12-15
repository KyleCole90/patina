//! `GET /courses/:course_id/assignments` (`AssignmentsController#index` HTML).

use crate::routes::auth::login_redirect;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::parse_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, insert_tutorial_js_env, section_list_json,
};
use crate::page::rce::{ToolContext, external_tools_display_hashes};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const EXTRA_RIGHTS: &[&'static str] = &[
    "read",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_grades",
    "read_grades",
    "view_all_grades",
    "manage",
    "moderate_forum",
    "read_as_admin",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "participate_as_student",
    "use_student_view",
];

const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

pub async fn assignments_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| assignments_index_inner(req, course, headers)).await
}

async fn assignments_index_inner(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    req.ctx.localized = true;
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if login_redirect::anon_can_read_course(&req, course_id).await? {
        Shell::load_anonymous(&req).await?
    } else {
        // `authorized_action(@context, nil, :read)`
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return login_redirect::unauthorized_to_login(&req, cookie).map(login_redirect::no_cache);
    };
    let ctx = CourseShell::load_k5(&req, &shell, course_id, EXTRA_RIGHTS).await?;
    if !ctx.can("read") {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                js_env_from_view: true, active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }
    if !ctx.tab_enabled(page::nav::TAB_ASSIGNMENTS) {
        // `render_tab_disabled`: flash notice and a redirect to the course
        return crate::routes::discussions::pages::redirect_course_tab_disabled(&req, &headers, &shell.base_url, course_id);
    }

    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let index_meta = store::course_index_meta(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    // `@context.require_assignment_group`: create default assignment group if absent.
    if store::active_assignment_group_count(pool, course_id).await? == 0 {
        store::ensure_default_assignment_group(
            pool,
            course_id,
            Some(course_env.root_account_id),
            req.ctx.clock.now_naive(),
        )
        .await?;
        // the new group's `group_weight` change runs `update_student_grades`:
        // `recompute_student_scores`, inline outside production
        let students = canvas_db::gradebook_rows::admin_visible_student_ids(pool, course_id).await?;
        // write-safety: a recomputation from the same rows; Rails' rerun writes the same scores
        canvas_db::grade_calculator::recompute_final_score(
            pool,
            &students,
            course_id,
            req.ctx.clock.now_naive(),
            Default::default(),
        )
        .await?;
    }
    let (gp_group, gp_rows) =
        canvas_db::gradebook_rows::course_grading_periods(pool, course_id, index_meta.enrollment_term_id.unwrap_or(0)).await?;

    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let (grading_scheme_json, points_based, scaling_factor) =
        super::pages::course_grading_standard_env(
            pool,
            course_id,
            index_meta.grading_standard_id,
            &account_ids,
            req.ctx.clock.now_naive(),
        )
        .await?;

    let root_settings = account_chain
        .first()
        .map(|a| Settings::parse(a.settings.as_deref()))
        .unwrap_or_else(|| Settings::parse(None));
    let default_tool = super::pages::default_tool_env(&root_settings);

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;

    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let post_to_sis = post_grades_flag
        || store::has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let discussion_checkpoints = fenv
        .feature_enabled(&account_target, "discussion_checkpoints")
        .await?;
    let peer_review_a2 = ctx.can("participate_as_student")
        && fenv
            .feature_enabled(&course_target, "assignments_2_student")
            .await?;
    let peer_review_alloc = fenv
        .feature_enabled(&course_target, "peer_review_allocation_and_grading")
        .await?;
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let newquizzes_on_quiz_page = fenv
        .feature_enabled(&root_target, "newquizzes_on_quiz_page")
        .await?;
    let show_additional_sg = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;
    let new_quizzes_by_default = fenv
        .feature_enabled(&course_target, "new_quizzes_by_default")
        .await?;
    let quizzes_next = fenv.feature_enabled(&course_target, "quizzes_next").await?;
    let quiz_lti_enabled = !newquizzes_on_quiz_page
        && quizzes_next
        && store::has_quiz_lti_tool(pool, course_id, &account_ids).await?;

    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;
    let viewer = (!shell.anonymous).then_some(UserId(me));

    // `PERMISSIONS.by_assignment_id` via `canvas_policy::coursework_facts`.
    let all_assignment_ids = store::course_all_assignment_ids(pool, course_id).await?;
    let mut by_assignment_id = Map::new();
    if !all_assignment_ids.is_empty() {
        let gscope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
            courses: vec![CourseId(course_id)],
            ..Default::default()
        };
        let mut facts = load_groups(pool, &gscope).await?;
        load_coursework(
            pool,
            &mut facts,
            &CourseworkScope {
                assignments: all_assignment_ids.clone(),
                ..Default::default()
            },
        )
        .await?;
        let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
        by_assignment_id = pflags
            .settle(&fenv, |features| {
                let p = Policy::new(&facts, features, now);
                let mut map = Map::new();
                for &aid in &all_assignment_ids {
                    if let Some(a) = facts.coursework.assignments.get(&aid) {
                        let mut m = Map::new();
                        m.insert("update".into(), json!(p.grants(a, viewer, "update")));
                        m.insert("delete".into(), json!(p.grants(a, viewer, "delete")));
                        m.insert(
                            "manage_assign_to".into(),
                            json!(p.grants(a, viewer, "manage_assign_to")),
                        );
                        map.insert(aid.to_string(), Value::Object(m));
                    }
                }
                map
            })
            .await?;
    }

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

    let (has_been_observer, observed_student_ids) = store::observer_info(pool, course_id, me).await?;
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

    let student_view_button = (ctx.can("use_student_view")
        && !ctx.tab_hidden(page::nav::TAB_ASSIGNMENTS))
    .then(|| format!("/courses/{course_id}/student_view/1"));

    if !req.html_format {
        // respond_to runs after the assignment group prefetch was set.
        let nf = page::error_pages::NotFound {
            active_tab: Some("assignments"),
            layout: Some(Box::new(move |mut page| {
                page.prefetches = prefetches;
                page.student_view_button = student_view_button;
                ctx.page(page)
            })),
            ..Default::default()
        };
        return page::error_pages::render_not_acceptable(&mut req, Some(&shell), &headers, nf).await;
    }

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let assignment_menu_tools = external_tools_display_hashes(
        pool, &shell.base_url, "assignment_menu", tool_ctx, &account_ids, &[], can_right,
    )
    .await?;
    let assignment_index_menu_tools = external_tools_display_hashes(
        pool, &shell.base_url, "assignment_index_menu", tool_ctx, &account_ids, &[], can_right,
    )
    .await?;
    let assignment_group_menu_tools = external_tools_display_hashes(
        pool, &shell.base_url, "assignment_group_menu", tool_ctx, &account_ids, &[], can_right,
    )
    .await?;
    let discussion_topic_menu_tools = external_tools_display_hashes(
        pool, &shell.base_url, "discussion_topic_menu", tool_ctx, &account_ids, &[], can_right,
    )
    .await?;
    let quiz_menu_tools = external_tools_display_hashes(
        pool, &shell.base_url, "quiz_menu", tool_ctx, &account_ids, &[], can_right,
    )
    .await?;

    let apply_weights = index_meta.group_weighting_scheme.as_deref() == Some("percent");
    let date_range = course_date_range_json(&course_env);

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
    // `set_default_tool_env!`
    for (k, v) in default_tool {
        env.insert(k.into(), v);
    }
    env.insert("VALID_DATE_RANGE".into(), date_range);
    env.insert("assignment_menu_tools".into(), Value::Array(assignment_menu_tools));
    env.insert("assignment_index_menu_tools".into(), Value::Array(assignment_index_menu_tools));
    env.insert("assignment_group_menu_tools".into(), Value::Array(assignment_group_menu_tools));
    env.insert("discussion_topic_menu_tools".into(), Value::Array(discussion_topic_menu_tools));
    env.insert("quiz_menu_tools".into(), Value::Array(quiz_menu_tools));
    env.insert(
        "current_user_has_been_observer_in_this_course".into(),
        json!(has_been_observer),
    );
    env.insert("observed_student_ids".into(), json!(observed_student_ids));
    env.insert("apply_assignment_group_weights".into(), json!(apply_weights));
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
        &ConditionalReleaseOpts {
            active_rules_at: Some(req.ctx.clock.now_naive()),
            can_read_or_manage_assignments,
        },
    )
    .await?;
    // `GradingPeriod.json_for(@context, @current_user)`
    if !gp_rows.is_empty() {
        let now = req.ctx.clock.now_naive();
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

    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    let sections = penv::active_course_sections(pool, course_id).await?;
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));

    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_name_len_flag =
        account_inherited_bool(&account_chain, "sis_assignment_name_length", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let max_name_length_required = sis_syncing && sis_name_len_flag && new_sis_integrations;
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
    let max_name_length = account_inherited_i64(&account_chain, "sis_assignment_name_length_input");
    let sis_name = root_settings
        .get("sis_name")
        .and_then(|v| match v {
            Yaml::String(s) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or("SIS");
    let post_to_sis_default =
        account_inherited_bool(&account_chain, "sis_default_grade_export", false);
    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_edit")
        || ctx.can("manage_tags_delete");
    let has_assignments = store::active_assignment_count(pool, course_id).await? > 0;
    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let show_speed_grader = !large_roster
        && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    env.insert("ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(), json!(assign_to_tags));
    env.insert("CAN_MANAGE_DIFFERENTIATION_TAGS".into(), json!(can_manage_tags));
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(peer_review_alloc),
    );
    env.insert("WEIGHT_FINAL_GRADES".into(), json!(apply_weights));
    env.insert("POST_TO_SIS_DEFAULT".into(), json!(post_to_sis_default));
    env.insert("SIS_INTEGRATION_SETTINGS_ENABLED".into(), json!(new_sis_integrations));
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert(
        "MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(),
        json!(max_name_length_required),
    );
    env.insert("MAX_NAME_LENGTH".into(), json!(max_name_length));
    env.insert("HAS_ASSIGNMENTS".into(), json!(has_assignments));
    env.insert("QUIZ_LTI_ENABLED".into(), json!(quiz_lti_enabled));
    env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(due_date_required));
    env.insert("MODERATED_GRADING_GRADER_LIMIT".into(), json!(10));
    env.insert("SHOW_SPEED_GRADER_LINK".into(), json!(show_speed_grader));
    env.insert(
        "FLAGS".into(),
        json!({
            "newquizzes_on_quiz_page": newquizzes_on_quiz_page,
            "show_additional_speed_grader_link": show_additional_sg,
            "new_quizzes_by_default": new_quizzes_by_default,
        }),
    );
    env.insert("grading_scheme".into(), grading_scheme_json);
    env.insert("points_based".into(), json!(points_based));
    env.insert("scaling_factor".into(), json!(scaling_factor));

    if let Some(due_time) =
        course_inherited_string(course_env.settings.as_deref(), &account_chain, "default_due_time")
    {
        if !due_time.is_empty() {
            env.insert("DEFAULT_DUE_TIME".into(), json!(due_time));
        }
    }

    let l = shell.locale.as_str();
    let course_name = course_env.name.as_deref().unwrap_or("");
    let title_assignments = crate::i18n::t(l, "titles.assignments", "Assignments", &[]);
    let title = crate::i18n::join_title(l, &[&title_assignments, course_name]);
    let k5_nick = if ctx.elementary_subject() {
        let friendly = Settings::parse(course_env.settings.as_deref())
            .str("alt_name")
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match friendly {
            Some(f) => Some(f),
            None => canvas_db::courses_rows::course_nickname_for_user(pool, me, course_id).await?,
        }
    } else {
        None
    };
    let display_name = k5_nick.clone().unwrap_or_else(|| course_name.to_string());

    let mut page = ctx.page_with_k5_mode(
        &shell,
        Page {
            title: Some(title),
            js_bundles: vec!["assignment_index"],
            css_bundles: vec!["new_assignments"],
            env,
            body_classes: vec!["with_item_groups"],
            keyboard_navigation: Some("true".into()),
            crumbs: vec![Crumb::link(
                crate::i18n::t(l, "crumbs.assignments", "Assignments", &[]),
                format!("/courses/{course_id}/assignments"),
            )],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content: "\n<div id=\"hidden\"></div>\n".into(),
            prefetches,
            padless: true,
            student_view_button,
            ..Page::default()
        },
        display_name,
    );
    if let (Some(nick), Some(first)) = (k5_nick, page.crumbs.first_mut()) {
        first.name = nick;
    }
    let res = page::render(&req, &shell, page).await?;
    // `log_asset_access(["assignments", @context], "assignments", "other")`
    if !shell.anonymous {
        let membership_type = canvas_db::courses_rows::first_course_enrollment_type(pool, course_id, me).await?;
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            me,
            course_id,
            course_env.root_account_id,
            &format!("assignments:course_{course_id}"),
            "assignments",
            "other",
            membership_type.as_deref(),
            None,
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    Ok(res)
}

fn account_inherited_i64(chain: &[penv::AccountSettingRow], key: &str) -> i64 {
    let mut value: i64 = 0;
    for acc in chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .is_some_and(|l| matches!(l, Yaml::Boolean(true)));
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::Integer(n)) => *n,
            Some(Yaml::String(s)) => s.parse().unwrap_or(0),
            _ => 0,
        };
        if locked {
            return parsed;
        }
        value = parsed;
    }
    value
}

fn course_inherited_string(
    course_settings: Option<&str>,
    account_chain: &[penv::AccountSettingRow],
    key: &str,
) -> Option<String> {
    let mut acc_val: Option<String> = None;
    for acc in account_chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .is_some_and(|l| matches!(l, Yaml::Boolean(true)));
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::String(s)) => Some(s.clone()),
            _ => None,
        };
        if locked {
            return parsed;
        }
        if parsed.is_some() {
            acc_val = parsed;
        }
    }
    let cs = Settings::parse(course_settings);
    match cs.get(key) {
        Some(Yaml::String(s)) => Some(s.clone()),
        _ => acc_val,
    }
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
    format!(
        "{base_url}/api/v1/courses/{course_id}/assignment_groups?{}",
        parts.join("&")
    )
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
