//! HTML pages & web actions for `Quizzes::QuizzesController`:
//! - `GET /courses/{course_id}/quizzes` (`quizzes#index`)
//! - `GET/POST /courses/{course_id}/quizzes/new` (`quizzes#new`)
//! - `DELETE /courses/{course_id}/quizzes/{id}` (`quizzes#destroy`)


use crate::routes::auth::login_redirect;
use axum::extract::{Path, Request, State};
use chrono::NaiveDateTime;
use axum::response::{IntoResponse, Response};
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::assignments_store as adb;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::not_found::{Before, course_not_found, find_active_course, quiz_unauthorized};
use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    CoursePerms, QuizJsonOpts, eval_course_perms, eval_quiz_rights, group_overrides_by_quiz,
    load_course_perm, parse_id, quiz_visible_to_user,
    serialize_quiz_json_parts,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, insert_tutorial_js_env, section_list_json,
};
use crate::page::rce::{
    RceContext, RceInputs, ToolContext, external_tools_display_hashes, insert_rce_js_env,
};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::redirect;

const EXTRA_RIGHTS: &[&'static str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_course_content_edit",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_grades",
    "view_all_grades",
    "participate_as_student",
    "view_quiz_answer_audits",
    "read_sis",
    "manage_sis",
    "read_question_banks",
    "direct_share",
    "manage_files_add",
    "manage_files_edit",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "use_student_view",
    "set_grading_scheme",
    "view_unpublished_items",
    "read_course_content",
    "select_final_grade",
];

// ============================================================================
// GET /courses/{course_id}/quizzes (`Quizzes::QuizzesController#index`)
// ============================================================================

pub async fn quizzes_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let cookie = req.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let headers = req.headers().clone();
    page::serve(app, req, move |req| quizzes_index_inner(req, course, cookie, headers)).await
}

async fn quizzes_index_inner(
    mut req: Req,
    raw_course: String,
    cookie: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("quizzes#index format suffix"));
    }
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#index non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    req.ctx.localized = true;
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else if login_redirect::anon_can_read_course(&req, course_id).await? {
        Shell::load_anonymous(&req).await?
    } else {
        // `authorized_action(@context, nil, :read)`
        return login_redirect::unauthorized_to_login(&req, cookie.as_deref()).map(login_redirect::no_cache);
    };
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, EXTRA_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("quizzes#index course row"))?;

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::load(&fenv, ContextRef::Course(course_id))
        .await?
        .ok_or(Fallback("quizzes#index course flag target"))?;
    let account_target = Target::load(&fenv, ContextRef::Account(course_env.account_id))
        .await?
        .ok_or(Fallback("quizzes#index account flag target"))?;
    let root_target = Target::load(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?
        .ok_or(Fallback("quizzes#index root flag target"))?;
    let site_admin_target = Target::load(&fenv, ContextRef::Account(shell.site_admin))
        .await?
        .ok_or(Fallback("quizzes#index site_admin flag target"))?;

    // Check AMS integration
    if fenv
        .feature_enabled(&root_target, "ams_root_account_integration")
        .await?
        && fenv
            .feature_enabled(&course_target, "ams_course_integration")
            .await?
    {
        return Err(Fallback("quizzes#index ams_integration_enabled"));
    }
    if !ctx.can("read") {
        // `rce_js_env` ran before the action refused
        let env = Box::pin(super::not_found::course_rce_env(&req, &shell, &ctx)).await?;
        let public = course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default());
        return quiz_unauthorized(&req, &shell, ctx, &headers, public, env).await;
    }
    if !ctx.tab_enabled(page::nav::TAB_QUIZZES) {
        return Err(Fallback("quizzes#index tab disabled"));
    }

    // Master courses / grading periods / outstanding overdue quiz submissions -> fallback
    let blueprint_course = qdb::course_has_master_course(pool, course_id).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let now = req.ctx.clock.now_naive();
    if qdb::course_has_outstanding_quiz_submissions(pool, course_id, now).await? {
        return Err(Fallback("quizzes#index outstanding overdue submissions"));
    }

    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let root_settings = account_chain
        .first()
        .map(|a| Settings::parse(a.settings.as_deref()))
        .unwrap_or_else(|| Settings::parse(None));

    let quizzes_next_flag = fenv.feature_enabled(&course_target, "quizzes_next").await?;
    let quiz_lti_url = qdb::quiz_lti_tool_url(pool, course_id, &account_ids).await?;
    let quiz_lti_enabled = quizzes_next_flag && quiz_lti_url.is_some();
    let newquizzes_on_quiz_page = fenv
        .feature_enabled(&root_target, "newquizzes_on_quiz_page")
        .await?;
    let quiz_lti_on_quizzes_page = newquizzes_on_quiz_page
        && quiz_lti_enabled
        && quiz_lti_url.as_deref() != Some("http://void.url.inseng.net");

    let me = shell.user.id;
    let viewer = (!shell.anonymous).then_some(me);
    let can_manage = ctx.can("manage_assignments_edit");
    let read_as_admin = ctx.can("read_as_admin");

    // Load classic quizzes for this course.
    let quizzes = qdb::list_course_quizzes(pool, course_id, !read_as_admin, None, None).await?;
    let qids: Vec<i64> = quizzes.iter().map(|q| q.id).collect();
    let aids: Vec<i64> = quizzes.iter().filter_map(|q| q.assignment_id).collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &qids, &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let ovs_by_quiz = group_overrides_by_quiz(&quizzes, &all_ovs);
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;

    // Build CoursePerms from CourseShell.
    let mut cp = CoursePerms {
        read: ctx.can("read"),
        read_as_admin,
        manage_assignments_add: ctx.can("manage_assignments_add"),
        manage_assignments_edit: can_manage,
        manage_assignments_delete: ctx.can("manage_assignments_delete"),
        manage_grades: ctx.can("manage_grades"),
        view_all_grades: ctx.can("view_all_grades"),
        participate_as_student: ctx.can("participate_as_student"),
        view_quiz_answer_audits: ctx.can("view_quiz_answer_audits"),
        read_sis: ctx.can("read_sis"),
        manage_sis: ctx.can("manage_sis"),
        account_membership_allows: false,
        course_is_public: false,
        user_is_student: ctx.can("participate_as_student") && !read_as_admin,
        user_has_been_student: ctx.can("participate_as_student"),
        user_has_been_admin: read_as_admin,
        user_is_observer: qdb::is_course_observer(pool, course_id, me).await?,
        has_limited_section_visibility: false,
        visible_section_ids: Vec::new(),
        ..CoursePerms::default()
    };
    super::common::load_observer_context(pool, course_id, viewer, &mut cp).await?;

    // Filter visible quizzes and sort by (due_date || Last, lowercase title).
    let mut visible: Vec<&QuizRow> = Vec::new();
    for q in &quizzes {
        let q_ovs: Vec<&QuizOverrideRow> = ovs_by_quiz
            .get(&q.id)
            .map(|idxs| idxs.iter().map(|&i| &all_ovs[i]).collect())
            .unwrap_or_default();
        if quiz_visible_to_user(q, &cp, viewer, &q_ovs, &ov_students, &student_secs)? {
            visible.push(q);
        }
    }
    visible.sort_by(|a, b| {
        let due_a = a.due_at.or(a.lock_at);
        let due_b = b.due_at.or(b.lock_at);
        let key_a = (due_a.is_none(), due_a, a.title.as_deref().unwrap_or("").to_lowercase());
        let key_b = (due_b.is_none(), due_b, b.title.as_deref().unwrap_or("").to_lowercase());
        key_a.cmp(&key_b)
    });

    let subs_quiz_ids = qdb::quiz_ids_with_student_submissions(pool, &qids).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let ver_map = qdb::version_numbers_batch(pool, "Quizzes::Quiz", &qids).await?;
    let mod_quiz_ids = qdb::quiz_ids_in_modules(pool, course_id, &qids).await?;
    let in_paced = qdb::course_enable_paces(pool, course_id).await?;
    let active_sections_count = qdb::course_active_section_count(pool, course_id).await?;

    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback("quizzes#index serializer course row"))?;

    let timer_autosubmit_flag = fenv
        .feature_enabled(&root_target, "timer_without_autosubmission")
        .await?;

    let mut quiz_options = Map::new();
    let mut assignment_quizzes = Vec::new();
    let mut open_quizzes = Vec::new();
    let mut survey_quizzes = Vec::new();
    // (sort key, json) for merging New Quizzes in
    let mut assignment_keyed: Vec<((bool, Option<NaiveDateTime>, String), Value)> = Vec::new();
    let mut survey_keyed: Vec<((bool, Option<NaiveDateTime>, String), Value)> = Vec::new();

    let ser_opts = QuizJsonOpts {
        skip_date_overrides: true,
        skip_lock_tests: true,
        skip_description: true,
        skip_permissions: cp.user_is_student,
        ..Default::default()
    };

    for q in &visible {
        let can_unpub = !subs_quiz_ids.contains(&q.id)
            && q.assignment_id.is_none_or(|aid| !subs_asg_ids.contains(&aid));
        quiz_options.insert(
            q.id.to_string(),
            json!({
                "can_update": can_manage,
                "can_unpublish": can_manage && can_unpub,
            }),
        );
        let q_ovs: Vec<&QuizOverrideRow> = ovs_by_quiz
            .get(&q.id)
            .map(|idxs| idxs.iter().map(|&i| &all_ovs[i]).collect())
            .unwrap_or_default();
        let am = q.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
        let rights = eval_quiz_rights(pool, &course_row, q, &cp, viewer, true, has_gp, req.ctx.clock.now_naive()).await?;
        let ver = ver_map.get(&q.id).copied().unwrap_or(0);
        let obj = serialize_quiz_json_parts(
            &shell.base_url,
            viewer,
            now,
            timer_autosubmit_flag,
            pool,
            &course_row,
            q,
            am,
            &cp,
            &rights,
            &q_ovs,
            &ov_students,
            &student_secs,
            active_sections_count,
            ver,
            can_unpub,
            mod_quiz_ids.contains(&q.id),
            in_paced,
            &ser_opts,
        )
        .await?;

        // `quizzes_json`: `master_course_api_restriction_data` for managers
        // (surveys go through `quizzes_next_json`, which only does it with new quizzes)
        let qtype = q.quiz_type.as_deref().unwrap_or("assignment");
        let mut obj = obj;
        if ctx.can("manage_assignments_edit") && qtype != "survey" && qtype != "graded_survey" && blueprint_course {
            if let (Some(Value::Object(mc)), Some(o)) = (
                super::common::quiz_master_course_data(pool, course_id, q, ctx.can("read_as_admin"))
                    .await?,
                obj.as_object_mut(),
            ) {
                for (k, v) in mc {
                    if k != "default_restrictions" {
                        o.insert(k, v);
                    }
                }
            }
        }

        let k = {
            let d = q.due_at.or(q.lock_at);
            (d.is_none(), d, q.title.as_deref().unwrap_or("").to_lowercase())
        };
        match qtype {
            "assignment" => {
                assignment_keyed.push((k, obj.clone()));
                assignment_quizzes.push(obj);
            }
            "practice_quiz" => open_quizzes.push(obj),
            "survey" | "graded_survey" => {
                survey_keyed.push((k, obj.clone()));
                survey_quizzes.push(obj);
            }
            _ => {}
        }
    }

    // `scoped_new_quizzes_index` when `quiz_lti_enabled?`: their options, and with
    // `newquizzes_on_quiz_page` the graded ones join the assignment list and
    // the survey ones the surveys, re-sorted (`quizzes_next_json`)
    if quiz_lti_enabled {
        let only_pub = !(cp.read_as_admin || cp.may_manage_assignments());
        let nqs = qdb::list_course_new_quiz_assignments_full(pool, course_id, only_pub, None).await?;
        if !nqs.is_empty() {
            let nq_bp_status = if blueprint_course && can_manage {
                canvas_db::master_courses::course_blueprint_status(pool, course_id).await?
            } else {
                canvas_db::master_courses::BlueprintStatus::None
            };
            let nq_ids: Vec<i64> = nqs.iter().map(|n| n.id).collect();
            let nq_ovs_all = qdb::active_overrides_for_quizzes(pool, &[], &nq_ids).await?;
            let nq_ov_ids: Vec<i64> = nq_ovs_all.iter().map(|o| o.id).collect();
            let nq_ov_students = qdb::override_student_ids(pool, &nq_ov_ids).await?;
            let nq_subs = qdb::assignment_ids_with_submissions(pool, &nq_ids).await?;
            let has_gp_periods = if has_gp { qdb::course_grading_periods(pool, course_id).await? } else { Vec::new() };
            let perms = super::overrides_api::NewQuizPerms {
                set_grading_scheme: ctx.can("set_grading_scheme"),
                view_unpublished_items: ctx.can("view_unpublished_items"),
                read_course_content: ctx.can("read_course_content"),
                select_final_grade: ctx.can("select_final_grade"),
            };
            let key = |due: Option<NaiveDateTime>, lock: Option<NaiveDateTime>, title: Option<&str>| {
                let d = due.or(lock);
                (d.is_none(), d, title.unwrap_or("").to_lowercase())
            };
            let mut graded: Vec<((bool, Option<NaiveDateTime>, String), Value)> = Vec::new();
            let mut surveys: Vec<((bool, Option<NaiveDateTime>, String), Value)> = Vec::new();
            for nq in &nqs {
                let ovs: Vec<&QuizOverrideRow> = nq_ovs_all.iter().filter(|o| o.assignment_id == Some(nq.id)).collect();
                if !super::common::new_quiz_visible_to_user(nq, &cp, viewer, &ovs, &nq_ov_students, &student_secs)? {
                    continue;
                }
                quiz_options.insert(
                    nq.id.to_string(),
                    json!({ "can_update": can_manage, "can_unpublish": can_manage && !nq_subs.contains(&nq.id) }),
                );
                if !newquizzes_on_quiz_page {
                    continue;
                }
                let mut v = super::overrides_api::serialize_new_quiz_json(
                    &shell.base_url, viewer, pool, &perms, &course_row, nq, &cp, &ovs, &nq_ov_students,
                    &student_secs, active_sections_count, in_paced, &has_gp_periods, now,
                )
                .await?;
                if !matches!(nq_bp_status, canvas_db::master_courses::BlueprintStatus::None) {
                    let nq_mid =
                        canvas_db::master_courses::content_migration_id(pool, "Assignment", nq.id)
                            .await?;
                    let mc_data = crate::master_courses::load_api_restriction_data(
                        pool,
                        course_id,
                        nq_bp_status,
                        "Assignment",
                        nq.id,
                        nq_mid.as_deref(),
                        canvas_db::master_courses::RestrictedModel::Assignment,
                    )
                    .await?;
                    if let Some(o) = v.as_object_mut() {
                        for (k, val) in mc_data {
                            o.insert(k, val);
                        }
                    }
                }
                let survey_type = nq
                    .settings
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| v.pointer("/new_quizzes/type").and_then(Value::as_str).map(str::to_string))
                    .is_some_and(|t| t == "graded_survey" || t == "ungraded_survey");
                let k = key(nq.due_at, nq.lock_at, nq.title.as_deref());
                if survey_type { surveys.push((k, v)) } else { graded.push((k, v)) }
            }
            type Keyed = Vec<((bool, Option<NaiveDateTime>, String), Value)>;
            let merge = |classic: Keyed, extra: Keyed| -> Vec<Value> {
                let mut all: Vec<_> = classic.into_iter().chain(extra).collect();
                all.sort_by(|a, b| a.0.cmp(&b.0));
                all.into_iter().map(|(_, v)| v).collect()
            };
            if newquizzes_on_quiz_page {
                // write-safety: a local merge, not users::merge
                assignment_quizzes = merge(std::mem::take(&mut assignment_keyed), graded);
                survey_quizzes = merge(std::mem::take(&mut survey_keyed), surveys);
            }
        }
    }

    // Feature flags & account settings for `ENV`
    // ApplicationController#feature_enabled?(:question_banks) is unconditionally true.
    let question_banks_flag = true;
    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let post_to_sis_enabled = post_grades_flag
        || qdb::has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let show_additional_sg = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let new_quizzes_by_default = fenv
        .feature_enabled(&course_target, "new_quizzes_by_default")
        .await?;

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
    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");
    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let show_speed_grader =
        !large_roster && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    let new_quizzes_selected: Value = if new_quizzes_by_default {
        json!("true")
    } else {
        Value::Null
    };

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let quiz_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "quiz_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;
    let quiz_index_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "quiz_index_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;

    let mut env = Map::new();

    // `before_action :rce_js_env`
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: !shell.anonymous,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin,
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    let sections = penv::active_course_sections(pool, course_id).await?;
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));

    env.insert(
        "QUIZZES".into(),
        json!({
            "assignment": assignment_quizzes,
            "open": open_quizzes,
            "surveys": survey_quizzes,
            "options": quiz_options,
        }),
    );
    env.insert(
        "URLS".into(),
        json!({
            "new_assignment_url": format!("{}/courses/{course_id}/assignments/new", shell.base_url),
            "new_quiz_url": format!("/courses/{course_id}/quizzes/new?fresh=1"),
            "new_quizzes_selection": format!("{}/api/v1/courses/{course_id}/quizzes", shell.base_url),
            "question_banks_url": format!("/courses/{course_id}/question_banks"),
            "assignment_overrides": format!("{}/api/v1/courses/{course_id}/quizzes/assignment_overrides", shell.base_url),
            "new_quizzes_assignment_overrides": format!("{}/api/v1/courses/{course_id}/new_quizzes/assignment_overrides", shell.base_url),
        }),
    );
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "create": ctx.can("manage_assignments_add"),
            "manage": can_manage,
            "read_question_banks": can_manage || ctx.can("read_question_banks"),
            "manage_assign_to": can_manage,
        }),
    );
    env.insert(
        "FLAGS".into(),
        json!({
            "question_banks": question_banks_flag,
            "post_to_sis_enabled": post_to_sis_enabled,
            "quiz_lti_enabled": quiz_lti_on_quizzes_page,
            "migrate_quiz_enabled": quiz_lti_enabled,
            "show_additional_speed_grader_link": show_additional_sg,
            "DIRECT_SHARE_ENABLED": ctx.can("direct_share"),
        }),
    );
    env.insert("quiz_menu_tools".into(), Value::Array(quiz_menu_tools));
    env.insert(
        "quiz_index_menu_tools".into(),
        Value::Array(quiz_index_menu_tools),
    );
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert("MAX_NAME_LENGTH".into(), json!(max_name_length));
    env.insert(
        "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
        json!(due_date_required),
    );
    env.insert(
        "MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(),
        json!(max_name_length_required),
    );
    env.insert(
        "SIS_INTEGRATION_SETTINGS_ENABLED".into(),
        json!(new_sis_integrations),
    );
    env.insert("NEW_QUIZZES_SELECTED".into(), new_quizzes_selected);
    env.insert("SHOW_SPEED_GRADER_LINK".into(), json!(show_speed_grader));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_gp));
    env.insert("COURSE_ID".into(), json!(course_id.to_string()));

    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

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
            include_active_rules: true,
            can_read_or_manage_assignments,
        },
    )
    .await?;

    let l = shell.locale.as_str();
    let course_name = course_env.name.as_deref().unwrap_or("");
    let quizzes_title = crate::i18n::t(l, "quizzes.quizzes.index.page_titles", "Quizzes", &[]);
    let title = format!("{quizzes_title}: {course_name}");
    let student_view_button = (ctx.can("use_student_view")
        && !ctx.tab_hidden(page::nav::TAB_QUIZZES))
    .then(|| format!("/courses/{course_id}/student_view/1"));

    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["quizzes_index"],
        css_bundles: vec!["quizzes"],
        env,
        body_classes: vec!["with_item_groups"],
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.quizzes", "Quizzes", &[]),
            format!("/courses/{course_id}/quizzes"),
        )],
        active_tab: Some("quizzes"),
        context_in_env: true,
        content: String::new(),
        student_view_button,
        ..Page::default()
    });
    let resp = page::render(&req, &shell, page).await?;
    // `log_asset_access(["quizzes", @context], "quizzes", "other")`, which
    // needs a user; logged once no Fallback can follow
    if !shell.anonymous {
        let membership_type = canvas_db::courses_rows::first_course_enrollment_type(pool, course_id, me).await?;
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            me,
            course_id,
            course_env.root_account_id,
            &format!("quizzes:course_{course_id}"),
            "quizzes",
            "other",
            membership_type.as_deref(),
            course_env.name.as_deref(),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    Ok(resp)
}

// ============================================================================
// GET / POST /courses/{course_id}/quizzes/new (`Quizzes::QuizzesController#new`)
// ============================================================================

pub async fn quizzes_new(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| {
        quizzes_new_action(call, course_id, lang, is_xhr)
    })
    .await
}

async fn quizzes_new_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    is_xhr: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    if !cp.manage_assignments_add {
        return Ok(unauthorized(&call));
    }

    // `quiz.due_at = params[:due_at]`: `Time.zone.parse`, and a date alone
    // becomes the end of that day (`infer_times`)
    let pool0 = call.ctx.app.db.default_pool();
    let due_at = match call.params.get("due_at").map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => {
            if !qdb::request_time_zone_is_utc(pool0, me, call.ctx.domain_root_account.id).await? {
                return Err(Fallback("quizzes#new due_at in a non-UTC zone"));
            }
            if raw.contains(':') {
                super::quizzes_api::parse_quiz_datetime(&crate::api::Param::Str(raw.to_string()), "quizzes#new unparseable due_at")?
            } else {
                let d = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                    .map_err(|_| Fallback("quizzes#new unparseable due_at"))?;
                d.and_hms_micro_opt(23, 59, 59, 999_999)
            }
        }
    };
    let assignment_group_id = match call.params.get("assignment_group_id").map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => Some(raw.parse::<i64>().map_err(|_| Fallback("quizzes#new non-numeric assignment_group_id"))?),
    };

    let title = call
        .params
        .get("title")
        .or_else(|| call.params.get("name"))
        .filter(|s| !s.is_empty())
        .unwrap_or("Unnamed Quiz");

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let quiz_id =
        qdb::insert_draft_quiz(pool, course.id, course.root_account_id, title, due_at, assignment_group_id, now).await?;

    // `named_context_url` is `only_path`; `redirect_to` makes it absolute
    let edit_path = format!("/courses/{}/quizzes/{}/edit", course.id, quiz_id);
    if is_xhr {
        Ok(call.json(json!({ "url": edit_path })))
    } else {
        Ok(redirect::found(&format!("{}{edit_path}", call.origin)).into_response())
    }
}

// ============================================================================
// DELETE /courses/{course_id}/quizzes/{id} (`Quizzes::QuizzesController#destroy`)
// ============================================================================

pub async fn quizzes_web_destroy(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"));
    api::serve_json(app, req, move |call| {
        quizzes_web_destroy_action(call, course_id, quiz_id, lang, wants_json)
    })
    .await
}

pub(super) const QUIZ_ASSIGNMENT_VERSION_LEAD: &[&str] = &[
    "points_possible", "description", "title", "due_at", "lock_at", "unlock_at",
    "only_visible_to_overrides", "submission_types", "assignment_group_id", "workflow_state",
    "final_grader_id", "grader_count", "grader_names_visible_to_final_grader",
    "grader_comments_visible_to_graders", "graders_anonymous_to_graders", "group_category_id",
    "turnitin_enabled", "vericite_enabled", "anonymous_grading", "moderated_grading",
    "lti_context_id", "peer_review_count", "peer_reviews", "context_type", "id",
];

pub(super) async fn quizzes_web_destroy_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    wants_json: bool,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;
    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    if !rights.delete {
        return Ok(unauthorized(&call));
    }
    if crate::master_courses::is_editing_restricted(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }
    // `for_assignment? && !assignment.deleted?`: (id, assignment group)
    let mut live_asg = None;
    if let Some(aid) = quiz.assignment_id {
        live_asg = adb::find_active_assignment_meta(pool, course.id, aid)
            .await?
            .map(|a| (a.id, a.assignment_group_id));
    }
    if let Some((aid, _)) = live_asg {
        // `assignment.destroy` cascades only through what `destroy_assignment_saves` covers
        if !qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?.is_empty()
            || adb::assignment_has_links_besides_quiz(pool, aid, quiz.id).await?
            || adb::assignment_grading_rubric_association_active(pool, aid).await?
            || adb::assignment_has_conditional_release_rows(pool, aid).await?
        {
            return Err(Fallback("quizzes#destroy linked assignment cascade"));
        }
        // its version yaml, before the quiz's save writes anything
        canvas_db::assignment_versions::load_attrs(pool, aid)
            .await
            .map_err(|_| Fallback("assignment destroy version yaml"))?;
    }

    let now = call.ctx.clock.now_naive();
    qdb::soft_delete_quiz(pool, quiz.id, now).await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        &["workflow_state"],
        true,
        now,
    )
    .await?;
    if let Some((aid, group_id)) = live_asg {
        // `Quizzes::Quiz#destroy` -> `assignment.destroy`; the version's
        // leading keys are the quiz sync's attribute writes
        crate::routes::assignments::api_crud::destroy_assignment_saves(
            &call,
            course.id,
            course.root_account_id,
            aid,
            group_id,
            QUIZ_ASSIGNMENT_VERSION_LEAD,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    if wants_json {
        // `render json: @quiz`: the destroy's writes lead, then the columns
        let mut quiz_deleted = quiz;
        quiz_deleted.workflow_state = "deleted".to_string();
        quiz_deleted.deleted_at = Some(now);
        quiz_deleted.updated_at = now;
        // `set_defaults`: `last_assignment_id = assignment_id_was`
        if quiz_deleted.assignment_id.is_some() {
            quiz_deleted.last_assignment_id = quiz_deleted.assignment_id;
        }
        let mut attrs = super::classic_writes::quiz_ar_attributes(&quiz_deleted)?;
        let mut m = Map::new();
        for k in ["context_id", "id", "workflow_state", "deleted_at"] {
            if let Some(v) = attrs.shift_remove(k) {
                m.insert(k.into(), v);
            }
        }
        m.extend(attrs);
        Ok(call.json(json!({ "quiz": m })))
    } else {
        let list_url = format!("{}/courses/{}/quizzes", call.origin, course.id);
        Ok(redirect::found(&list_url).into_response())
    }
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
