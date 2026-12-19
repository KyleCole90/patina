//! HTML edit page for `Quizzes::QuizzesController#edit`:
//! - `GET /courses/{course_id}/quizzes/{id}/edit`
//!
//! Renders `app/views/quizzes/quizzes/new.html.erb` and its partials
//! (`_quiz_edit`, `_quiz_edit_header`, `_quiz_edit_details`, `_quiz_edit_questions`,
//! `_quiz_edit_conditional_release`, `_quiz_edit_form_actions`, `_display_question`,
//! `_display_answer`, `_question_group`, `_question_teaser`, `_form_question`,
//! `_form_answer`, `_find_question_from_bank`, `_move_question`, `_equations_help`).
//!
//! Security: requires `rights.update` on the quiz; unauthorized requests fall back
//! to Rails's standard HTML authorization response.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{
    self as qdb, QuizGroupRow, QuizOverrideRow, QuizQuestionRow, QuizRow,
};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found};
use super::common::{
    QuizJsonOpts, decode_yaml_json, eval_quiz_rights, fmt_time, quiz_visible_to_user,
    serialize_quiz_json_parts,
};
use super::show_page::{
    course_perms_from_shell, html_escape, masked_csrf_token, quiz_display_title, render_quiz_type,
    render_score, render_score_to_keep,
};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json,
    insert_conditional_release_js_env, section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

const EDIT_RIGHTS: &[&'static str] = &[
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
];

const QUIZ_QUESTIONS_DETAIL_LIMIT: usize = 25;
const QUIZ_MAX_COMBINATION_COUNT: i64 = 200;

pub async fn quizzes_edit(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| quizzes_edit_inner(req, headers, course, id)).await
}

/// Rewrites a decoded question's display HTML fields the way `_display_question`
/// and `_display_answer` run `user_content(...)` / `Sanitize.clean`, saving the
/// raw `question_text` and `text_after_answers` under `__raw_*` for `<textarea>`s.
pub(super) async fn rewrite_question_display_html(
    ureq: &crate::user_content::Req<'_>,
    ctx_type: &'static str,
    ctx_id: i64,
    viewer: Option<i64>,
    is_public: bool,
    location: &str,
    qd: &mut Value,
) -> Result<(), Fallback> {
    let uc = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx: None,
        location: Some(location),
        viewer,
        is_public,
    };
    if let Some(obj) = qd.as_object_mut() {
        for (key, raw_key) in [
            ("question_text", "__raw_question_text"),
            ("text_after_answers", "__raw_text_after_answers"),
        ] {
            if let Some(raw) = obj.get(key).and_then(Value::as_str).map(str::to_string) {
                obj.insert(raw_key.to_string(), Value::String(raw.clone()));
                if !raw.is_empty() {
                    let rewritten = crate::user_content::rewrite_html(ureq, &raw, &uc).await?;
                    let html = canvas_a11y::user_content::quiz_equation_accessibility(&rewritten)
                        .unwrap_or(rewritten);
                    obj.insert(key.to_string(), Value::String(html));
                }
            }
        }
        for key in [
            "correct_comments_html",
            "incorrect_comments_html",
            "neutral_comments_html",
        ] {
            if let Some(raw) = obj.get(key).and_then(Value::as_str).map(str::to_string) {
                if !raw.is_empty() {
                    let clean = crate::user_content::sanitize(&raw)?;
                    let rewritten = crate::user_content::rewrite_html(ureq, &clean, &uc).await?;
                    obj.insert(key.to_string(), Value::String(rewritten));
                }
            }
        }
        if let Some(Value::Array(arr)) = obj.get_mut("answers") {
            for a in arr.iter_mut() {
                if let Some(aobj) = a.as_object_mut() {
                    for key in ["html", "left_html"] {
                        if let Some(raw) = aobj.get(key).and_then(Value::as_str).map(str::to_string) {
                            if !raw.is_empty() {
                                let rewritten = crate::user_content::rewrite_html(ureq, &raw, &uc).await?;
                                aobj.insert(key.to_string(), Value::String(rewritten));
                            }
                        }
                    }
                    if let Some(raw) = aobj.get("comments_html").and_then(Value::as_str).map(str::to_string) {
                        if !raw.is_empty() {
                            let clean = crate::user_content::sanitize(&raw)?;
                            let rewritten = crate::user_content::rewrite_html(ureq, &clean, &uc).await?;
                            aobj.insert("comments_html".to_string(), Value::String(rewritten));
                        }
                    }
                }
            }
        }
    }
    Ok(())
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

fn course_default_due_time(settings: Option<&str>) -> Option<String> {
    let s = Settings::parse(settings);
    match s.get("default_due_time") {
        Some(Yaml::String(v)) if !v.trim().is_empty() => Some(v.clone()),
        _ => None,
    }
}

async fn quizzes_edit_inner(
    req: Req,
    headers: axum::http::HeaderMap,
    raw_course: String,
    raw_quiz: String,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#edit non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Edit)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, EDIT_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(mut quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Edit)).await;
    };
    let quiz_id = quiz.id;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let me = shell.user.id;
    let course_is_public = course_env.is_public.unwrap_or(false);
    let cp = course_perms_from_shell(pool, &ctx, course_id, course_is_public, me).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), visible, has_gp, req.ctx.clock.now_naive()).await?;

    if !rights.update {
        // `render_unauthorized_action`
        let public = course_is_public.then(|| course_env.name.clone().unwrap_or_default());
        // `before_action :rce_js_env` ran before the action refused
        let mut rce = Map::new();
        Box::pin(insert_rce_js_env(
            &mut rce,
            &RceInputs {
                pool,
                test_mode: req.ctx.app.test_mode,
                domain: &shell.host,
                has_user: true,
                context: RceContext::Course {
                    account_id: course_env.account_id,
                    can_upload_files: ctx.can("manage_files_add"),
                    can_edit_files: ctx.can("manage_files_edit"),
                    read_as_admin: cp.read_as_admin,
                    files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
                },
                account_chain: None,
            },
        ))
        .await?;
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            // `use_new_math_equation_handling?` is false for `quizzes#edit`
            Box::new(move |mut p| {
                p.legacy_math = true;
                p.env.extend(rce);
                ctx.page(p)
            }),
            public.as_deref(),
            Some("quizzes"),
            false,
        )
        .await;
    }

    let crumb = quiz.title.clone().unwrap_or_default();
    if let Some(t) = req.params.get("title") {
        quiz.title = Some(t.to_string());
    }
    if let Some(due) = req.params.get("due_at") {
        let zone = crate::time_parse::request_zone(&req.ctx).await?;
        quiz.due_at = crate::time_parse::zone_parse(&zone, due, req.ctx.clock.now_naive()).ok().flatten();
    }
    if let Some(id) = req.params.get("assignment_group_id") {
        quiz.assignment_group_id = (!id.trim().is_empty()).then(|| crate::api::paginate::ruby_to_i(id));
    }

    let master_course_data =
        super::common::quiz_master_course_data(pool, course_id, &quiz, ctx.can("read_as_admin")).await?;
    // Restricted child content renders locked fields in the edit form.
    let locks = master_course_data.as_ref().map_or(Locks::default(), |m| {
        let object = m.get("is_master_course_child_content") == Some(&json!(true))
            && m.get("restricted_by_master_course") == Some(&json!(true));
        let r = |k: &str| m.pointer(&format!("/master_course_restrictions/{k}")).is_some_and(|v| v.as_bool() == Some(true));
        Locks { object, content: object && r("content"), points: object && r("points") }
    });
    if locks.content && quiz.description.is_none() {
        return Err(Fallback::nil_method("html_safe"));
    }
    let has_student_submissions = qdb::quiz_has_student_submissions(pool, quiz.id).await?;


    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let rendered_api_desc = super::common::api_description(
        &ureq,
        &quiz,
        course_id,
        Some(me),
        cp.course_is_public,
    )
    .await?;

    let groups = qdb::list_quiz_groups(pool, quiz.id).await?;
    // `@banks_hash = get_banks(@quiz)`
    let bank_ids: Vec<i64> = groups.iter().filter_map(|g| g.assessment_question_bank_id).collect();
    let banks = if bank_ids.is_empty() { Vec::new() } else { qdb::quiz_group_banks(pool, &bank_ids).await? };
    let questions = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    // past the limit the root questions render as `_question_teaser`
    let teasers = questions.len() > QUIZ_QUESTIONS_DETAIL_LIMIT;

    // Decode questions and validate they are supported by our direct renderer.
    let mut math_changes = Vec::new();
    let mut decoded_questions: Vec<(QuizQuestionRow, Value)> = Vec::with_capacity(questions.len());
    for mut q in questions {
        if req.params.get("fixup_quiz_math_questions") == Some("1")
            && let Some(yaml) = super::math::fix(q.question_data.as_deref(), Some((q.id, q.assessment_question_id)))
        {
            math_changes.push((q.id, yaml.clone()));
            q.question_data = Some(yaml);
        }
        let mut qd = decode_yaml_json(q.question_data.as_deref())?.unwrap_or_else(|| json!({}));
        let qtype = qd
            .get("question_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        // a calculated question renders its variables and solutions when editing
        if qtype == "calculated_question" && !(teasers && q.quiz_group_id.is_none()) && calculated_holders(Some(&qd)).is_none() {
            return Err(Fallback::raised("ActionView::Template::Error", "invalid calculated question variables".into()));
        }
        let loc = format!("quiz_question_{}", q.id);
        rewrite_question_display_html(&ureq, "Course", course_id, Some(me), cp.course_is_public, &loc, &mut qd).await?;
        decoded_questions.push((q, qd));
    }

    // Load active assignment groups; create the default group below after all fallbacks pass.
    let mut asg_groups = qdb::list_course_assignment_groups(pool, course_id).await?;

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

    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let sis_max_name_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_max_name_length", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
    let max_name_length_required = sis_syncing && sis_max_name_flag && new_sis_integrations;
    let max_name_length = if max_name_length_required {
        account_inherited_i64(&account_chain, "sis_assignment_name_length")
    } else {
        0
    };
    // `Assignment.sis_grade_export_enabled?`: the `post_grades` flag or a tool
    let sis_grade_export_enabled = fenv.feature_enabled(&course_target, "post_grades").await?
        || qdb::has_post_grades_lti_tool(
            pool,
            course_id,
            &account_chain.iter().map(|a| a.id).collect::<Vec<_>>(),
        )
        .await?;
    // `AssignmentUtil.post_to_sis_friendly_name`: the root account's `sis_name`
    let sis_name = account_chain
        .first()
        .and_then(|a| match Settings::parse(a.settings.as_deref()).get("sis_name") {
            Some(Yaml::String(s)) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "SIS".to_string());

    let suppress_assignments =
        account_inherited_bool(&account_chain, "suppress_assignments", false);
    let suppress_assignment = if suppress_assignments {
        Some(match quiz.assignment_id {
            Some(id) => qdb::find_assignment_ar(pool, id).await?.is_some_and(|a| a.suppress_assignment),
            None => false,
        })
    } else { None };

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");
    let timer_without_autosubmission = fenv
        .feature_enabled(&root_target, "timer_without_autosubmission")
        .await?;
    let lockdown_browser = fenv
        .feature_enabled(&course_target, "lockdown_browser")
        .await?;
    // ApplicationController#feature_enabled?(:question_banks) is unconditionally true.
    let question_banks_enabled = true;
    let additional_speedgrader_links = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;
    // `ConditionalRelease::Service.enabled_in_context?`: the inherited course setting
    let conditional_release_enabled = crate::page::env_helpers::course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "conditional_release",
        false,
    );
    let course_pace_mastery = fenv
        .feature_enabled(&root_target, "course_pace_pacing_with_mastery_paths")
        .await?;
    let in_paced = qdb::course_enable_paces(pool, course_id).await?;
    let is_horizon = qdb::course_is_horizon(pool, course_id).await?;

    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let asg_meta = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let asg_title = asg_meta.and_then(|m| m.title.as_deref());
    let display_title = quiz_display_title(&quiz, asg_title);
    // `check_box :quiz, :post_to_sis, checked: assignment ? assignment.post_to_sis
    //   : @context.account.sis_default_grade_export[:value]`
    let post_to_sis = sis_grade_export_enabled.then(|| {
        let checked = match quiz.assignment_id {
            Some(_) => asg_meta.and_then(|m| m.post_to_sis).unwrap_or(false),
            None => account_inherited_bool(&account_chain, "sis_default_grade_export", false),
        };
        (checked, sis_name.clone())
    });
    let mod_ids = qdb::quiz_ids_in_modules(pool, course_id, &[quiz.id]).await?;
    let is_module_item = mod_ids.contains(&quiz.id);

    let sections = penv::active_course_sections(pool, course_id).await?;
    let sec_names: HashMap<i64, String> = sections
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();

    // Load student names for any ADHOC overrides.
    let mut adhoc_uids: Vec<i64> = Vec::new();
    for ov in &all_ovs {
        if ov.set_type == "ADHOC" {
            if let Some(uids) = ov_students.get(&ov.id) {
                adhoc_uids.extend(uids.iter().copied());
            }
        }
    }
    adhoc_uids.sort_unstable();
    adhoc_uids.dedup();
    let student_names = qdb::user_names_by_ids(pool, &adhoc_uids).await?;

    // Load group metadata for any Group overrides.
    let group_ids: Vec<i64> = all_ovs
        .iter()
        .filter(|ov| ov.set_type == "Group")
        .filter_map(|ov| ov.set_id)
        .collect();
    let groups_meta = qdb::groups_override_meta(pool, &group_ids).await?;

    // Build `ASSIGNMENT_OVERRIDES` JSON matching `Api::V1::AssignmentOverride#assignment_overrides_json`.
    let module_ids = all_ovs.iter().filter_map(|ov| ov.context_module_id).collect::<Vec<_>>();
    let module_names = canvas_db::assignments_store::context_module_names_by_ids(pool, &module_ids)
        .await?.into_iter().collect::<std::collections::HashMap<_, _>>();
    let mut ovs_json = Vec::new();
    for ov in &all_ovs {
        let mut o = Map::new();
        o.insert("id".into(), json!(ov.id));
        o.insert(
            "title".into(),
            json!(ov.title.as_deref().unwrap_or("")),
        );
        o.insert("unassign_item".into(), json!(ov.unassign_item));
        if let Some(id) = ov.context_module_id {
            o.insert("context_module_id".into(), json!(id));
            o.insert("context_module_name".into(), json!(module_names.get(&id)));
        }
        if let Some(aid) = ov.assignment_id {
            o.insert("assignment_id".into(), json!(aid));
        }
        if let Some(qid) = ov.quiz_id {
            o.insert("quiz_id".into(), json!(qid));
        }
        if ov.due_at_overridden {
            o.insert("due_at".into(), fmt_time(ov.due_at));
            o.insert("all_day".into(), json!(false));
            o.insert("all_day_date".into(), Value::Null);
        }
        if ov.unlock_at_overridden {
            o.insert("unlock_at".into(), fmt_time(ov.unlock_at));
        }
        if ov.lock_at_overridden {
            o.insert("lock_at".into(), fmt_time(ov.lock_at));
        }
        match ov.set_type.as_str() {
            "CourseSection" => {
                if let Some(sid) = ov.set_id {
                    o.insert("course_section_id".into(), json!(sid));
                    if let Some(name) = sec_names.get(&sid) {
                        o.insert("title".into(), json!(name));
                    }
                }
            }
            "ADHOC" => {
                let uids = ov_students.get(&ov.id).cloned().unwrap_or_default();
                if uids.is_empty() {
                    continue;
                }
                o.insert("student_ids".into(), json!(uids));
                let stu_arr: Vec<Value> = uids
                    .iter()
                    .map(|uid| {
                        json!({
                            "id": uid,
                            "name": student_names.get(uid).map(String::as_str).unwrap_or("")
                        })
                    })
                    .collect();
                o.insert("students".into(), Value::Array(stu_arr));
            }
            "Course" => {
                if let Some(cid) = ov.set_id {
                    o.insert("course_id".into(), json!(cid));
                }
            }
            "Noop" => {
                if let Some(nid) = ov.set_id {
                    o.insert("noop_id".into(), json!(nid));
                }
            }
            "Group" => {
                if let Some(gid) = ov.set_id {
                    let Some(gm) = groups_meta.get(&gid) else {
                        continue;
                    };
                    o.insert("group_id".into(), json!(gid));
                    o.insert("non_collaborative".into(), json!(gm.non_collaborative));
                    o.insert("group_category_id".into(), json!(gm.group_category_id));
                    if let Some(name) = &gm.name {
                        o.insert("title".into(), json!(name));
                    }
                }
            }
            _ => {}
        }
        ovs_json.push(Value::Object(o));
    }

    let active_sections_count = sections.len() as i64;
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpublish = qdb::quiz_ids_with_student_submissions(pool, &[quiz.id]).await?.is_empty() && quiz
        .assignment_id
        .is_none_or(|aid| !subs_asg_ids.contains(&aid));
    let now = req.ctx.clock.now_naive();
    shell.configure_dates()?;
    let mut quiz_json_val = serialize_quiz_json_parts(
        &req.ctx,
        &shell.base_url,
        Some(me),
        now,
        timer_without_autosubmission,
        pool,
        &course_row,
        &quiz,
        asg_meta,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpublish,
        is_module_item,
        in_paced,
        &QuizJsonOpts::default(),
    )
    .await?;
    if let Some(rendered) = rendered_api_desc {
        super::common::set_api_description(&mut quiz_json_val, rendered);
    }

    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: cp.read_as_admin,
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    // (`set_download_submission_dialog_title` runs only for show and statistics)
    // `set_section_list_js_env` runs before the action's `js_env(hash)`
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));
    env.insert("ASSIGNMENT_ID".into(), json!(quiz.assignment_id));
    env.insert("ASSIGNMENT_OVERRIDES".into(), Value::Array(ovs_json));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert(
        "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
        json!(due_date_required),
    );
    env.insert("QUIZ".into(), quiz_json_val);
    env.insert(
        "QUIZZES_URL".into(),
        json!(format!("{}/courses/{course_id}/quizzes", shell.base_url)),
    );
    env.insert(
        "QUIZ_IP_FILTERS_URL".into(),
        json!(format!(
            "{}/api/v1/courses/{course_id}/quizzes/{quiz_id}/ip_filters",
            shell.base_url
        )),
    );
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("quizzes"));
    let regrades = qdb::current_regrade_options(pool, quiz.id, ver).await?
        .into_iter().map(|(id, option)| (id.to_string(), Value::String(option))).collect();
    env.insert("REGRADE_OPTIONS".into(), Value::Object(regrades));
    env.insert(
        "quiz_max_combination_count".into(),
        json!(QUIZ_MAX_COMBINATION_COUNT),
    );
    env.insert("SHOW_QUIZ_ALT_TEXT_WARNING".into(), json!(true));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_gp));
    env.insert(
        "MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(),
        json!(max_name_length_required),
    );
    env.insert("MAX_NAME_LENGTH".into(), json!(max_name_length));
    env.insert("IS_MODULE_ITEM".into(), json!(is_module_item));
    env.insert(
        "context_rubric_associations_url".into(),
        json!(format!("/courses/{course_id}/rubric_associations")),
    );
    if has_gp {
        let term = canvas_db::discussions_store::course_enrollment_term_id(pool, course_id).await?;
        let (group, rows) = canvas_db::gradebook_rows::course_grading_periods(pool, course_id, term.unwrap_or(0)).await?;
        let (periods, _) = crate::routes::gradebook::build_grading_periods_json(
            pool, &fenv, &shell, &ctx, group.as_ref(), &rows, now,
        ).await?;
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }
    if let Some(mc) = master_course_data {
        env.insert("MASTER_COURSE_DATA".into(), mc);
    }
    if ctx.can("read") {
        env.insert("COURSE_ID".into(), json!(course_id.to_string()));
    }
    if let Some(ddt) = course_default_due_time(course_env.settings.as_deref()) {
        env.insert("DEFAULT_DUE_TIME".into(), json!(ddt));
    }
    let can_read_or_manage = ctx.can("read")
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
            active_rules_at: None,
            can_read_or_manage_assignments: can_read_or_manage,
        },
    )
    .await?;
    env.insert("QUIZZES".into(), json!({ "QUIZ": true }));

    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = crate::page::env_helpers::course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let can_view_speed_grader =
        !large_roster && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    if asg_groups.is_empty() {
        let default_group = qdb::create_default_course_assignment_group(
            pool,
            course_id,
            course_env.root_account_id,
            req.ctx.clock.now_naive(),
        )
        .await?;
        asg_groups.push(default_group);
    }

    // `form_tag` adds a token only while forgery protection is on
    let csrf = if req.ctx.csrf.protect { masked_csrf_token(&req) } else { String::new() };
    let current_group_id = asg_meta
        .and_then(|m| m.assignment_group_id)
        .or(quiz.assignment_group_id);
    let cancel_url = match req.params.get("return_to").map(str::trim).filter(|s| !s.is_empty()) {
        Some(rt) => clean_return_to(rt, &shell.base_url)
            .unwrap_or_else(|| format!("/courses/{course_id}/quizzes/{quiz_id}")),
        None => format!("/courses/{course_id}/quizzes/{quiz_id}"),
    };

    let content = render_edit_content(EditContentArgs {
        scheme: &req.scheme,
        course_id,
        quiz: &quiz,
        display_title: &display_title,
        asg_groups: &asg_groups,
        current_group_id,
        groups: &groups,
        decoded_questions: &decoded_questions,
        teasers,
        can_delete: rights.delete,
        can_read_question_banks: ctx.can("read_question_banks"),
        question_banks_enabled,
        timer_without_autosubmission,
        lockdown_browser,
        additional_speedgrader_links,
        can_view_speed_grader,
        conditional_release_enabled,
        course_pace_mastery: course_pace_mastery && conditional_release_enabled && in_paced,
        is_horizon,
        csrf: &csrf,
        cancel_url: &cancel_url,
        has_student_submissions,
        post_to_sis,
        suppress_assignment,
        locks,
        banks: &banks,
    });

    let page_title = if !display_title.is_empty() {
        display_title.clone()
    } else {
        "New Quiz".to_string()
    };

    let page = ctx.page_k5_mode(&shell, Page {
        legacy_math: true,
        flash_now: if has_student_submissions {
            vec![(
                "notice",
                "Keep in mind, some students have already taken or started taking this quiz".to_string(),
            )]
        } else {
            Vec::new()
        },
        title: Some(page_title),
        js_bundles: vec!["quizzes"],
        css_bundles: vec![
            "quizzes",
            "tinymce",
            "conditional_release_editor",
            "side_tabs_table",
        ],
        env,
        // `named_context_url` crumbs render as paths
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(crumb, format!("/courses/{course_id}/quizzes/{quiz_id}")),
        ],
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        content,
        ..Page::default()
    });
    let response = page::render(&req, &shell, page).await?;
    super::math::save(pool, math_changes, qdb::MathTarget::Quiz(quiz_id), now).await;
    Ok(response)
}

/// Blueprint child content locks (`MASTER_COURSE_DATA` restrictions):
/// `object` (restricted at all), `content`, and `points`.
#[derive(Clone, Copy, Default)]
pub(super) struct Locks {
    pub object: bool,
    pub content: bool,
    pub points: bool,
}

struct EditContentArgs<'a> {
    /// `request.scheme`, for the CDN host on images
    scheme: &'a str,
    course_id: i64,
    quiz: &'a QuizRow,
    display_title: &'a str,
    asg_groups: &'a [(i64, String)],
    current_group_id: Option<i64>,
    groups: &'a [QuizGroupRow],
    decoded_questions: &'a [(QuizQuestionRow, Value)],
    /// `quiz_questions.active.size > QUIZ_QUESTIONS_DETAIL_LIMIT`
    teasers: bool,
    can_delete: bool,
    can_read_question_banks: bool,
    question_banks_enabled: bool,
    timer_without_autosubmission: bool,
    lockdown_browser: bool,
    additional_speedgrader_links: bool,
    can_view_speed_grader: bool,
    conditional_release_enabled: bool,
    course_pace_mastery: bool,
    is_horizon: bool,
    csrf: &'a str,
    cancel_url: &'a str,
    has_student_submissions: bool,
    /// The "Sync to SIS" option: whether it's checked, and the SIS name.
    post_to_sis: Option<(bool, String)>,
    suppress_assignment: Option<bool>,
    locks: Locks,
    /// `@banks_hash`: `(id, title, context_type, context_id, active question count)`
    banks: &'a [(i64, Option<String>, String, i64, i64)],
}

fn render_edit_content(a: EditContentArgs<'_>) -> String {
    let cid = a.course_id;
    let qid = a.quiz.id;
    let mut out = String::with_capacity(32 * 1024);

    let _ = write!(
        out,
        "<h1 class=\"screenreader-only\">{}</h1>\n\
         <div id=\"quiz_edit_wrapper\" class=\"mathjax_ignore\">\n\
         <div class=\"form\">\n{}\
         <div style=\"display: none;\" id=\"quiz_urls\">\n\
           <a href=\"/courses/{cid}/quizzes/{qid}\" class=\"update_quiz_url\">&nbsp;</a>\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/questions\" class=\"add_question_url\">&nbsp;</a>\n\
           <a href=\"/api/v1/courses/{cid}/quizzes/{qid}/reorder\" class=\"reorder_questions_url\">&nbsp;</a>\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/groups\" class=\"add_group_url\">&nbsp;</a>\n\
         </div>\n",
        html_escape(a.display_title),
        if a.has_student_submissions {
            let t = "Students have either already taken or started taking this quiz, so be careful\nabout editing it.  If you change any quiz questions in a significant way, you\nmay want to consider regrading students who took the old version of the quiz.\n";
            format!(
                "    <div class=\"alert alert-info\" id=\"student_submissions_warning\">\n      <i class=\"icon-warning\"></i><span class=\"screenreader-only\">{t}</span> {t}\n    </div>\n"
            )
        } else {
            String::new()
        }
    );

    // Header bar (`_quiz_edit_header.erb`)
    render_edit_header(&mut out, &a);

    // Tabs (`_quiz_edit.erb`)
    out.push_str(
        "<div id=\"quiz_tabs\" class=\"ui-tabs-minimal\">\n\
         <ul id=\"quiz_tabs_tab_list\">\n\
           <li><a href=\"#options_tab\">Details</a></li>\n\
           <li><a href=\"#questions_tab\">Questions</a></li>\n",
    );
    if a.conditional_release_enabled {
        out.push_str("  <li><a href=\"#mastery-paths-editor\">Mastery Paths</a></li>\n");
    }
    out.push_str("</ul>\n");

    render_edit_details(&mut out, &a);
    render_edit_questions(&mut out, &a);

    if a.conditional_release_enabled {
        out.push_str(
            "<div id=\"mastery-paths-editor\">\n\
               <div id=\"conditional_release_target\"></div>\n\
             </div>\n",
        );
    }
    out.push_str("</div>\n");

    // Form actions (`_quiz_edit_form_actions.erb`)
    out.push_str(
        "<div class=\"form-actions\" id=\"quiz_edit_actions\">\n\
         <div class=\"row-fluid\">\n\
           <div class=\"span6 notify\">\n\
             <label for=\"quiz_notify_of_update\" class=\"checkbox\">\n\
               <input type=\"checkbox\" name=\"quiz[notify_of_update]\" id=\"quiz_notify_of_update\" value=\"1\" />\n\
               Notify users this quiz has changed\n\
             </label>\n\
           </div>\n\
           <div class=\"span6\">\n",
    );
    let _ = write!(
        out,
        "    <a role=\"button\" class=\"btn\" id=\"cancel_button\" href=\"{}\">Cancel</a>\n",
        html_escape(a.cancel_url)
    );
    if !a.quiz.is_published() && !a.is_horizon {
        out.push_str(
            "    <button type=\"submit\" class=\"save_and_publish btn btn-publish\">Save &amp; Publish</button>\n",
        );
    }
    out.push_str(
        "    <button type=\"submit\" class=\"save_quiz_button btn btn-primary\">Save</button>\n\
           </div>\n\
         </div>\n\
         </div>\n\
         </div>\n\
         </div>\n",
    );

    // Trailing hidden dialogs (`new.html.erb:35-61`)
    out.push_str(
        "<div class=\"question_generated\" style=\"display: none;\">\n\
           <div class=\"question_generated_description\"></div>\n\
           <textarea style=\"width: 600px; height: 400px;\" id=\"copy_paste_box\"></textarea>\n\
         </div>\n",
    );
    render_equations_help(&mut out);
    out.push_str(
        "<div id=\"ip_filters_dialog\" style=\"display: none;\">\n\
           <h2>What are Quiz IP Filters?</h2>\n\
           <p class=\"explanation\">Quiz IP filters are a way to limit access to quizzes to\n\
         computers in a specified IP range.  Filters can be a comma-separated\n\
         list of addresses, or an address followed by a mask\n\
         (&quot;192.168.217.1&quot;, &quot;192.168.217.1/24&quot; or &quot;192.168.217.1/255.255.255.0&quot;).</p>\n\
           <p class=\"searching_message\">Retrieving Filters...</p>\n\
           <table class=\"filters\" style=\"display: none;\">\n\
             <tbody>\n\
               <tr class=\"ip_filter blank\" style=\"display: none;\" title=\"Click to select this filter\">\n\
                 <td class=\"name_and_account\">\n\
                   <div class=\"name\">&nbsp;</div>\n\
                   <div class=\"account\">&nbsp;</div>\n\
                 </td>\n\
                 <td class=\"filter\">&nbsp;</td>\n\
               </tr>\n\
             </tbody>\n\
           </table>\n\
         </div>\n",
    );
    out
}

fn render_edit_header(out: &mut String, a: &EditContentArgs<'_>) {
    let cid = a.course_id;
    let qid = a.quiz.id;
    let pts = render_score(a.quiz.points_possible);
    out.push_str(
        "<div class=\"header-bar\">\n\
         <div class=\"header-bar-right\">\n\
           <div class=\"header-group-left\">\n\
             <span id=\"quiz_display_points_possible\">\n",
    );
    let _ = write!(
        out,
        "      Points <span style=\"margin-left:5px\" class=\"points_possible\">{pts}</span>\n\
             </span>\n"
    );
    if a.quiz.is_published() {
        out.push_str(
            "    <span id='quiz-draft-state' class='published-status published'>\n\
               <i class=\"icon-publish icon-Solid\"></i><span class=\"screenreader-only\">Published</span>\n\
               Published\n\
             </span>\n",
        );
    } else {
        out.push_str(
            "    <span id='quiz-draft-state' class='published-status unpublished'>\n\
               <i class=\"icon-unpublished\"></i><span class=\"screenreader-only\">Not Published</span>\n\
               Not Published\n\
             </span>\n",
        );
    }
    out.push_str(
        "  </div>\n\
           <div class=\"header-group-right\">\n\
             <div class=\"admin-links al-dropdown__container\">\n\
               <a class=\"al-trigger btn\" role=\"button\" aria-haspopup=\"true\" aria-owns=\"manage-toolbar\" href=\"#\">\n\
                 <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
                 <span class=\"screenreader-only\">Manage</span>\n\
               </a>\n\
               <ul id=\"manage-toolbar\" class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\">\n",
    );
    if let Some(aid) = a.quiz.assignment_id {
        let _ = write!(
            out,
            "        <li role=\"presentation\">\n\
                       <a href=\"#\" rel=\"/courses/{cid}/assignments/{aid}/rubric\" class=\"show_rubric_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-rubric\"></i><span class=\"screenreader-only\">Show Rubric</span>\n\
                         Show Rubric\n\
                       </a>\n\
                     </li>\n"
        );
        if a.additional_speedgrader_links && a.quiz.is_published() && a.can_view_speed_grader {
            let _ = write!(
                out,
                "        <li role=\"presentation\">\n\
                           <a href=\"/courses/{cid}/gradebook/speed_grader?assignment_id={aid}\" target=\"_blank\" rel=\"noopener\" tabindex=\"-1\" role=\"menuitem\" class=\"speed-grader-link-quiz\">\n\
                             <i class=\"icon-speed-grader\"><span class=\"screenreader-only\">SpeedGrader</span></i>\n\
                             SpeedGrader\n\
                           </a>\n\
                         </li>\n"
            );
        }
        let _ = write!(
            out,
            "        <a href=\"/courses/{cid}/rubrics\" class=\"icon-rubric\" id=\"add_rubric_url\" style=\"display:none\">&nbsp;</a>\n"
        );
    }
    if !a.locks.object {
    out.push_str("        <li role=\"presentation\">\n");
    if a.can_delete {
        let _ = write!(
            out,
            "          <a href=\"/courses/{cid}/quizzes/{qid}\" class=\"delete_quiz_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-trash\"></i><span class=\"screenreader-only\">Delete</span>\n\
                         Delete\n\
                       </a>\n"
        );
    } else {
        out.push_str(
            "          <a class=\"disabled delete_quiz_link\" tabindex=\"-1\" role=\"menuitem\" aria-disabled=\"true\">\n\
                         <i class=\"icon-trash\"></i><span class=\"screenreader-only\">Delete</span>\n\
                         Delete\n\
                       </a>\n",
        );
    }
    out.push_str("        </li>\n");
    }
    out.push_str(
        "</ul>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         </div>\n",
    );
}

fn render_checkbox(out: &mut String, name: &str, id: &str, checked: bool) {
    let chk = if checked { " checked=\"checked\"" } else { "" };
    let _ = write!(
        out,
        "<input name=\"{name}\" type=\"hidden\" value=\"0\" autocomplete=\"off\" />\
         <input type=\"checkbox\" value=\"1\"{chk} name=\"{name}\" id=\"{id}\" />"
    );
}

fn render_edit_details(out: &mut String, a: &EditContentArgs<'_>) {
    let cid = a.course_id;
    let q = a.quiz;
    let title_val = q.title.as_deref().unwrap_or("");
    let desc_val = q.description.as_deref().unwrap_or("");
    let (title_block, desc_block) = if a.locks.content {
        (
            format!(
                "<h1 id=\"quiz_title\" class=\"title\">{t}</h1>\n<input type=\"hidden\" name=\"quiz[title]\" value=\"{t}\"/>\n",
                t = html_escape(title_val)
            ),
            format!(
                "<div id=\"quiz_description\" class=\"quiz_description\">\n{desc_val}\n</div>\n<input type=\"hidden\" name=\"description\" value=\"{}\"/>\n",
                html_escape(desc_val)
            ),
        )
    } else {
        (
            format!(
                "<label for=\"quiz_title\" class=\"bold form-control__label\">Quiz Title<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
                 <input maxlength=\"254\" autofocus=\"autofocus\" required=\"required\" class=\"form-control__input\" aria-describedby=\"quiz_title_message\" size=\"254\" type=\"text\" value=\"{}\" name=\"quiz[title]\" id=\"quiz_title\" />\n\
                 <div class=\"form-control__message input-message__container hidden\">\n\
                   <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                   <span id=\"quiz_title_message\" class=\"input-message__text\"></span>\n\
                 </div>\n",
                html_escape(title_val)
            ),
            format!(
                "<label for=\"quiz_description\" class=\"bold\">Quiz Instructions</label>\n\
                 <textarea id=\"quiz_description\" style=\"display: none;width: 100%;margin: 0px auto;height: 125px\">{}</textarea>\n",
                html_escape(desc_val)
            ),
        )
    };
    let qtype = q.quiz_type.as_deref().unwrap_or("assignment");
    let pts_display = if qtype == "survey" {
        String::new()
    } else {
        render_score(q.points_possible)
    };
    let aa = q.allowed_attempts.unwrap_or(1);
    let aa_input = if aa == -1 { 1 } else { aa };
    let sp = q.scoring_policy.as_deref().unwrap_or("keep_highest");

    let _ = write!(
        out,
        "<div id=\"options_tab\">\n\
         <form id=\"quiz_options_form\" class=\"form-horizontal-quiz\" action=\"/courses/{cid}/quizzes/{}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />{}\n\
         <div style=\"position: relative;\">\n\
           <div class=\"form-control title\" id=\"quiz-title-container\">\n\
             {title_block}\
           </div>\n\
           <div style=\"margin: 15px 0 25px;\">\n\
             {desc_block}\
           </div>\n\
           <fieldset>\n\
             <div class=\"control-group\">\n\
               <label class=\"control-label\" for=\"quiz_assignment_id\">Quiz Type</label>\n\
               <div class=\"controls\">\n\
                 <select name=\"quiz[quiz_type]\" id=\"quiz_assignment_id\">\n",
        q.id,
        csrf_input(a.csrf),
    );
    for t in ["practice_quiz", "assignment", "graded_survey", "survey"] {
        let sel = if qtype == t { " selected" } else { "" };
        let _ = write!(
            out,
            "          <option value='{t}'{sel} >{}</option>\n",
            render_quiz_type(Some(t))
        );
    }
    out.push_str(
        "        </select>\n\
               </div>\n\
             </div>\n\
             <div class=\"control-group\">\n\
               <label class=\"control-label\" for=\"quiz_assignment_group_id\">Assignment Group</label>\n\
               <div class=\"controls\">\n\
                 <select name=\"quiz[assignment_group_id]\" id=\"quiz_assignment_group_id\">\n",
    );
    for (gid, gname) in a.asg_groups {
        let sel = if a.current_group_id == Some(*gid) {
            " selected"
        } else {
            " "
        };
        let _ = write!(
            out,
            "          <option value=\"{gid}\"{sel}>{}</option>\n",
            html_escape(gname)
        );
    }
    let pts_hidden = if qtype == "graded_survey" {
        ""
    } else {
        "display: none;"
    };
    let _ = write!(
        out,
        "        </select>\n\
               </div>\n\
             </div>\n\
             <div class=\"control-group form-control points-possible\" id=\"quiz_points_possible\" style=\"{pts_hidden}\">\n\
               <label class=\"control-label form-control__label\" for=\"quiz_points_possible\">Score</label>\n\
               <div class=\"controls\">\n\
                 <input class=\"form-control__input\" style=\"width: 50px;\" required=\"required\" value=\"{}\" aria-describedby=\"graded_survey_points_message\" type=\"text\" name=\"quiz[points_possible]\" id=\"quiz_points_possible\" /> pts\n\
                 <div class=\"form-control__message input-message__container\" data-original-text=\"Students will automatically receive full credit once they take the survey\">\n\
                   <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                   <span id=\"graded_survey_points_message\" class=\"input-message__text\">Students will automatically receive full credit once they take the survey</span>\n\
                 </div>\n\
               </div>\n\
             </div>\n\
",
        html_escape(&pts_display)
    );
    if let Some(checked) = a.suppress_assignment {
        out.push_str("<div class=\"controls\">\n<p class=\"option-caption\"><strong>Grading Visibility</strong></p>\n\
                      <label class=\"checkbox\" id=suppress_assignment_option>\n");
        render_checkbox(out, "quiz[suppress_assignment]", "quiz_suppress_assignment", checked);
        out.push_str("\n Hide from gradebook view and student grades view\n</label>\n</div>\n");
    }
    out.push_str("<div class=\"control-group\">\n<div class=\"controls\">\n\
                  <p class=\"option-caption\"><strong>Options</strong></p>\n");
    if let Some((checked, name)) = &a.post_to_sis {
        out.push_str("<label class=\"checkbox\" id=post_to_sis_option>\n");
        render_checkbox(out, "quiz[post_to_sis]", "quiz_post_to_sis", *checked);
        let _ = write!(out, "\n Sync to {}\n        </label>\n", html_escape(name));
    }
    out.push_str("<label class=\"checkbox\" for=\"quiz_shuffle_answers\">\n");
    render_checkbox(out, "quiz[shuffle_answers]", "quiz_shuffle_answers", q.shuffle_answers);
    out.push_str(" Shuffle Answers\n        </label>\n");

    let tl_checked = if q.time_limit.is_some() { " checked" } else { "" };
    let tl_val = q.time_limit.map(|v| format!(" value=\"{v}\"")).unwrap_or_default();
    let _ = write!(
        out,
        "        <div class=\"inline-input\">\n\
                   <label class=\"checkbox inline nowrap inline-input__label\" for=\"time_limit_option\">\n\
                     <input type=\"checkbox\"{tl_checked} name=\"time_limit\" id=\"time_limit_option\"/>\n\
                     Time Limit\n\
                   </label>\n\
                   <div class=\"form-control time-limit\">\n\
                     <div class=\"form-control__wrapper\">\n\
                       <input id=\"quiz_time_limit\" class=\"form-control__input\" style=\"width: 30px;\" aria-label=\"How many minutes?\" aria-describedby=\"time_limit__message\" type=\"text\"{tl_val} name=\"quiz[time_limit]\" />\n\
                       <label class=\"time-limit__label\" for=\"quiz_time_limit\">Minutes</label>\n\
                     </div>\n\
                     <div class=\"form-control__message input-message__container hidden\">\n\
                       <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                       <span id=\"time_limit__message\" class=\"input-message__text\"></span>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n"
    );

    if a.timer_without_autosubmission {
        let hide = if q.time_limit.is_none() {
            "display: none;"
        } else {
            ""
        };
        let _ = write!(
            out,
            "        <label class=\"checkbox\" for=\"quiz_disable_timer_autosubmission\" style=\"margin-left:12px;{hide}\">\n"
        );
        render_checkbox(
            out,
            "quiz[disable_timer_autosubmission]",
            "quiz_disable_timer_autosubmission",
            q.disable_timer_autosubmission,
        );
        out.push_str(" Disable Automatic Submission\n        </label>\n");
    }

    let survey_hide = if q.is_survey() { "" } else { "display: none;" };
    let _ = write!(
        out,
        "        <div class=\"quiz_survey_setting\" style=\"{survey_hide}\">\n\
                   <label class=\"checkbox\" for=\"quiz_anonymous_submissions\">\n"
    );
    render_checkbox(
        out,
        "quiz[anonymous_submissions]",
        "quiz_anonymous_submissions",
        q.anonymous_submissions,
    );
    out.push_str(" Keep Submissions Anonymous\n          </label>\n        </div>\n");

    // Multiple Attempts
    let multi_checked = if aa != 1 { " checked" } else { "" };
    let limit_checked = if aa > 1 { " checked" } else { "" };
    let _ = write!(
        out,
        "        <!-- Multiple Attempts -->\n\
                 <div class=\"option-group\">\n\
                   <label class=\"checkbox\" for=\"multiple_attempts_option\">\n\
                     <input type=\"checkbox\"{multi_checked} name=\"multiple_attempts\" value=\"1\" id=\"multiple_attempts_option\" />\n\
                     Allow Multiple Attempts\n\
                   </label>\n\
                   <div class=\"options\" id=\"multiple_attempts_suboptions\">\n\
                     <div>\n\
                       <label for=\"keep_score_select\" class=\"inline\">Quiz Score to Keep</label>\n\
                       <select id=\"keep_score_select\" name=\"quiz[scoring_policy]\">\n"
    );
    for policy in ["keep_highest", "keep_latest", "keep_average"] {
        let sel = if sp == policy { " selected=\"selected\"" } else { "" };
        let _ = write!(
            out,
            "                <option{sel} value=\"{policy}\">{}</option>\n",
            render_score_to_keep(Some(policy))
        );
    }
    let _ = write!(
        out,
        "              </select>\n\
                     </div>\n\
                     <div style=\"display: flex; margin-top:10px\">\n\
                       <label for=\"limit_attempts_option\" class=\"checkbox inline nowrap\">\n\
                         <input type=\"checkbox\"{limit_checked} name=\"limit_attempts\" id=\"limit_attempts_option\"/>\n\
                         Allowed Attempts\n\
                       </label>\n\
                       <div style=\"display: flex; flex-direction: column\">\n\
                         <input tabindex=\"0\" value=\"{aa_input}\" aria-label=\"Number of allowed attempts\" class=\"form-control__input\" required=\"required\" aria-describedby=\"allowed_attempts__message\" type=\"text\" name=\"quiz[allowed_attempts]\" id=\"quiz_allowed_attempts\" />\n\
                         <div style=\"margin-bottom:10px\" class=\"form-control__message input-message__container hidden\" data-original-text=\"\">\n\
                           <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                           <span id=\"allowed_attempts__message\" class=\"input-message__text\"></span>\n\
                         </div>\n\
                       </div>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n"
    );

    // Response / Correct Answer visibility
    let never_checked = if q.hide_results.as_deref() != Some("always") {
        " checked"
    } else {
        ""
    };
    let last_att_checked = if q.hide_results.as_deref() == Some("until_after_last_attempt") {
        " checked"
    } else {
        ""
    };
    let show_ca_at = q
        .show_correct_answers_at
        .map(|t| format!(" value=\"{}\"", t.utc_iso()))
        .unwrap_or_default();
    let hide_ca_at = q
        .hide_correct_answers_at
        .map(|t| format!(" value=\"{}\"", t.utc_iso()))
        .unwrap_or_default();
    let _ = write!(
        out,
        "        <!-- Response/CA Visibility -->\n\
                 <div class=\"option-group\">\n\
                   <label class=\"checkbox\" for=\"never_hide_results\">\n\
                     <input type=\"hidden\" name=\"quiz[hide_results][never]\" value=\"0\"/>\n\
                     <input type=\"checkbox\" name=\"quiz[hide_results][never]\" value=\"1\" id=\"never_hide_results\"{never_checked} />\n\
                     Let Students See Their Quiz Responses (Incorrect Questions Will Be Marked in Student Feedback)\n\
                   </label>\n\
                   <div class=\"show_quiz_results_options options\">\n\
                     <div id=\"hide_results_only_after_last_holder\">\n\
                       <label class=\"checkbox\" for=\"hide_results_only_after_last\">\n\
                         <input type=\"hidden\" name=\"quiz[hide_results][last_attempt]\" value=\"0\"/>\n\
                         <input type=\"checkbox\" name=\"quiz[hide_results][last_attempt]\" value=\"1\" id=\"hide_results_only_after_last\"{last_att_checked} />\n\
                         Only After Their Last Attempt\n\
                       </label>\n\
                     </div>\n\
                     <div>\n\
                       <label class=\"checkbox\" for=\"quiz_one_time_results\">\n"
    );
    render_checkbox(out, "quiz[one_time_results]", "quiz_one_time_results", q.one_time_results);
    out.push_str(
        " Only Once After Each Attempt\n\
                       </label>\n\
                     </div>\n\
                     <div>\n\
                       <label class=\"checkbox\" for=\"quiz_show_correct_answers\">\n",
    );
    render_checkbox(
        out,
        "quiz[show_correct_answers]",
        "quiz_show_correct_answers",
        q.show_correct_answers,
    );
    out.push_str(
        " Let Students See The Correct Answers\n\
                       </label>\n\
                     </div>\n\
                     <div id=\"quiz_show_correct_answers_options\" class=\"options\">\n\
                       <div>\n\
                         <div id=\"quiz_show_correct_answers_last_attempt_container\">\n\
                           <label class=\"checkbox\" for=\"quiz_show_correct_answers_last_attempt\">\n",
    );
    render_checkbox(
        out,
        "quiz[show_correct_answers_last_attempt]",
        "quiz_show_correct_answers_last_attempt",
        q.show_correct_answers_last_attempt,
    );
    let _ = write!(
        out,
        " Only After Their Last Attempt\n\
                           </label>\n\
                         </div>\n\
                         <div class=\"show-correct-answers form-control\">\n\
                           <div class=\"form-control__wrapper date_field_container inline\">\n\
                             <label for=\"quiz_show_correct_answers_at\" class=\"inline form-control__label\">Show Correct Answers at</label>\n\
                             <label class=\"screenreader-only form-control__label\" id=\"show_correct_answers_accessible_label\">Show Correct Answers At Format Like YYYY-MM-DD hh:mm</label>\n\
                             <div class=\"form-control__inline-wrapper\">\n\
                               <input class=\"input-medium date_field form-control__input\" type=\"text\"{show_ca_at} aria-labelledby=\"show_correct_answers_accessible_label\" data-tooltip=\"\" title=\"YYYY-MM-DD hh:mm\" aria-describedby=\"hide_correct_answers_at_message\" name=\"quiz[show_correct_answers_at]\" id=\"quiz_show_correct_answers_at\" />\n\
                             </div>\n\
                           </div>\n\
                         </div>\n\
                       </div>\n\
                       <div class=\"hide-correct-answers form-control\">\n\
                         <div class=\"form-control__wrapper date_field_container inline\">\n\
                           <label for=\"quiz_hide_correct_answers_at\" class=\"inline form-control__label\">Hide Correct Answers at</label>\n\
                           <label class=\"screenreader-only form-control__label\" id=\"hide_correct_answers_accessible_label\">Hide Correct Answers At Format Like YYYY-MM-DD hh:mm</label>\n\
                           <div class=\"form-control__inline-wrapper\">\n\
                             <input class=\"input-medium date_field\" type=\"text\"{hide_ca_at} aria-labelledby=\"hide_correct_answers_accessible_label\" data-tooltip=\"\" title=\"YYYY-MM-DD hh:mm\" aria-describedby=\"hide_correct_answers_at_message\" name=\"quiz[hide_correct_answers_at]\" id=\"quiz_hide_correct_answers_at\" />\n\
                             <div class=\"form-control__message input-message__container hidden\">\n\
                               <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                               <span id=\"show_answers__message\" class=\"input-message__text\"></span>\n\
                             </div>\n\
                           </div>\n\
                         </div>\n\
                       </div>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n"
    );

    // OQAAT
    let oqaat_chk = if q.one_question_at_a_time {
        " checked=\"checked\""
    } else {
        ""
    };
    let oqaat_style = if q.one_question_at_a_time {
        ""
    } else {
        "display:none;"
    };
    let cgb_chk = if q.cant_go_back {
        " checked=\"checked\""
    } else {
        ""
    };
    let _ = write!(
        out,
        "        <!-- OQAAT -->\n\
                 <div class=\"option-group\">\n\
                   <label class=\"checkbox\" for=\"quiz_one_question_at_a_time\">\n\
                     <input type=\"hidden\" name=\"quiz[one_question_at_a_time]\" value=\"0\" autocomplete=\"off\" />\n\
                     <input type=\"checkbox\" name=\"quiz[one_question_at_a_time]\" id=\"quiz_one_question_at_a_time\" value=\"1\" class=\"element_toggler\"{oqaat_chk} />\n\
                     Show one question at a time\n\
                   </label>\n\
                   <div id=\"one_question_at_a_time_options\" style=\"{oqaat_style}\" class=\"options\">\n\
                     <label class=\"checkbox\" for=\"quiz_cant_go_back\">\n\
                       <input type=\"hidden\" name=\"quiz[cant_go_back]\" value=\"0\" autocomplete=\"off\" />\n\
                       <input type=\"checkbox\" name=\"quiz[cant_go_back]\" id=\"quiz_cant_go_back\" value=\"1\"{cgb_chk} />\n\
                       Lock questions after answering\n\
                     </label>\n\
                   </div>\n\
                 </div>\n"
    );

    // Quiz Restrictions
    let ac = q.access_code.as_deref().unwrap_or("");
    let ac_chk = if !ac.trim().is_empty() { " checked" } else { "" };
    let ipf = q.ip_filter.as_deref().unwrap_or("");
    let ipf_chk = if !ipf.trim().is_empty() { " checked" } else { "" };
    let ipf_aria = if !ipf.trim().is_empty() { "true" } else { "false" };
    let _ = write!(
        out,
        "        <p class=\"option-caption\"><strong>Quiz Restrictions</strong></p>\n\
                 <!-- Quiz Restrictions -->\n\
                 <div class=\"option-group\">\n\
                   <label class=\"checkbox\" for=\"enable_quiz_access_code\">\n\
                     <input type=\"checkbox\"{ac_chk} id=\"enable_quiz_access_code\">\n\
                     Require an access code\n\
                   </label>\n\
                   <div class=\"options control-group form-control access-code screenreader-only\">\n\
                     <label for=\"quiz_access_code\" class=\"bold form-control__label\">Required access code<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
                     <input type=\"text\" tabindex=\"-1\" name=\"quiz[access_code]\" id=\"quiz_access_code\" value=\"{}\" aria-describedby=\"access_code_message\" class=\"form-control__input\" />\n\
                     <div class=\"form-control__message input-message__container\" data-original-text=\"ex: Password85\">\n\
                       <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                       <span id=\"access_code_message\" class=\"input-message__text\">ex: Password85</span>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n\
                 <div class=\"option-group\">\n\
                   <label class=\"checkbox\" for=\"enable_quiz_ip_filter\">\n\
                     <input type=\"checkbox\"{ipf_chk} id=\"enable_quiz_ip_filter\">\n\
                     Filter IP Addresses\n\
                   </label>\n\
                   <div class=\"form-control ip-filter options control-group screenreader-only\" aria-hidden=\"{ipf_aria}\">\n\
                     <label for=\"quiz_ip_filter\" class=\"bold form-control__label\">Filter by IP address<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
                     <div class=\"form-control__wrapper\">\n\
                       <input type=\"text\" class=\"form-control__input\" tabindex=\"-1\" name=\"quiz[ip_filter]\" id=\"quiz_ip_filter\" value=\"{}\" maxlength=\"255\" aria-describedby=\"filter_ip_message\" />\n\
                       <a class=\"ip_filtering_link\" title=\"Find IP Address Filter\" aria-label=\"Find IP Address Filter\" tabindex=\"-1\" href=\"#\"><img alt=\"Find IP Address Filter\" src=\"{img_find}\" /></a>\n\
                     </div>\n\
                     <div class=\"form-control__message input-message__container\" data-original-text=\"ex: 192.168.217.1\">\n\
                       <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                       <span id=\"filter_ip_message\" class=\"input-message__text\">ex: 192.168.217.1</span>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n",
        html_escape(ac),
        html_escape(ipf),
        img_find = super::show_page::image_url(a.scheme, "find.png"),
    );

    if a.lockdown_browser {
        out.push_str(
            "        <div class=\"option-group\">\n\
                       <label class=\"checkbox\" for=\"quiz_require_lockdown_browser\">\n",
        );
        render_checkbox(
            out,
            "quiz[require_lockdown_browser]",
            "quiz_require_lockdown_browser",
            super::common::requires_lockdown_browser(q.require_lockdown_browser),
        );
        out.push_str(
            " Require Respondus LockDown Browser\n\
                       </label>\n\
                       <div id=\"lockdown_browser_suboptions\" class=\"options\" style=\"display: none;\">\n\
                         <label class=\"checkbox\" for=\"quiz_require_lockdown_browser_for_results\">\n",
        );
        render_checkbox(
            out,
            "quiz[require_lockdown_browser_for_results]",
            "quiz_require_lockdown_browser_for_results",
            super::common::requires_lockdown_browser(q.require_lockdown_browser_for_results),
        );
        out.push_str(
            " Required to view quiz results\n\
                         </label>\n\
                       </div>\n\
                     </div>\n",
        );
    }

    out.push_str(
        "      </div>\n\
             </div>\n\
           </fieldset>\n\
           <div id=\"overrides-wrapper\">\n\
             <label class=\"control-label\">Assign</label>\n\
             <div class=\"quiz-overrides-column-right js-assignment-overrides overrideFormFlex\"></div>\n\
           </div>\n",
    );
    if a.course_pace_mastery {
        out.push_str(
            "      <div>\n\
                     <label class=\"control-label\">Mastery Paths</label>\n\
                     <div class=\"quiz-overrides-column-right js-assignment-overrides-mastery-paths overrideFormFlex\"></div>\n\
                   </div>\n",
        );
    }
    out.push_str("</div>\n</form>\n");
    out.push_str(&super::show_page::prefetch_assignment_external_tools(a.course_id));
    out.push_str("</div>\n");
}

enum RootEntry<'a> {
    Group(&'a QuizGroupRow, Vec<(&'a QuizQuestionRow, &'a Value)>),
    Question(&'a QuizQuestionRow, &'a Value),
}

impl<'a> RootEntry<'a> {
    fn sort_key(&self) -> (i32, i64) {
        match self {
            RootEntry::Group(g, _) => (g.position.unwrap_or(i32::MAX), g.id),
            RootEntry::Question(q, _) => (q.position.unwrap_or(i32::MAX), q.id),
        }
    }
}

fn render_edit_questions(out: &mut String, a: &EditContentArgs<'_>) {
    let cid = a.course_id;
    let qid = a.quiz.id;

    // Group questions by `quiz_group_id`.
    let mut by_group: HashMap<i64, Vec<(&QuizQuestionRow, &Value)>> = HashMap::new();
    let mut entries: Vec<RootEntry<'_>> = Vec::new();
    for (q, qd) in a.decoded_questions {
        if let Some(gid) = q.quiz_group_id {
            by_group.entry(gid).or_default().push((q, qd));
        } else {
            entries.push(RootEntry::Question(q, qd));
        }
    }
    for g in a.groups {
        let mut gqs = by_group.remove(&g.id).unwrap_or_default();
        gqs.sort_by_key(|(q, _)| (q.position.unwrap_or(i32::MAX), q.id));
        entries.push(RootEntry::Group(g, gqs));
    }
    entries.sort_by_key(RootEntry::sort_key);

    let (disabled, hint) = if a.teasers {
        (
            // (`<%= "disabled='disabled'" %>`: an escaped string)
            "\n           disabled=&#39;disabled&#39;\n    ",
            "    <span id='question-detail-disabled' class='hint'>\n      NOTE: Question details not available when more than 25.\n    </span>\n",
        )
    } else {
        (" ", "")
    };
    let _ = write!(
        out,
        "<div id=\"questions_tab\">\n\
           <div id=\"show_question_details_wrap\">\n\
             <input type=\"checkbox\" id=\"show_question_details\"{disabled}/>\n\
             <label for=\"show_question_details\"> Show Question Details</label>\n\
             <br/>\n\
         {hint}\
           </div>\n\
           <div id=\"questions\" class=\"question_editing brief show_correct_answers\" style=\"border-width:0\">\n",
    );

    for entry in &entries {
        match entry {
            RootEntry::Group(g, gqs) => {
                let bank = g.assessment_question_bank_id.and_then(|b| a.banks.iter().find(|x| x.0 == b));
                render_question_group(out, cid, qid, Some(g), gqs, a.can_read_question_banks, a.csrf, a.locks, bank);
            }
            RootEntry::Question(q, qd) if a.teasers => render_question_teaser(out, a.scheme, cid, qid, Some((q, qd))),
            RootEntry::Question(q, qd) => {
                render_display_question(out, cid, qid, Some((q, qd)), false, None, a.locks);
            }
        }
    }

    out.push_str("</div>\n");

    // Blank / template partials required by `quizzes.js`
    render_question_teaser_blank(out, a.scheme, cid, qid);
    render_display_question(out, cid, qid, None, false, None, a.locks);
    // `render :partial => "display_answer", :object => nil`: a blank
    // `QuestionType`, so no answer type and no entry type
    render_display_answer(out, None, None, "", "", false);
    render_form_answer_template(out, a.scheme);
    render_form_question_template(out, a.locks, "200");
    render_question_group(out, cid, qid, None, &[], a.can_read_question_banks, a.csrf, a.locks, None);
    render_find_question_from_bank(out, cid, qid);
    render_move_question(out);

    if a.locks.content || a.locks.points {
        out.push_str("</div>\n");
        return;
    }
    out.push_str(
        "<div style=\"text-align: center; margin: -1px 1px 1px\" class=\"add_question question_editing\">\n\
           <a href=\"#\" class=\"add_question_link btn\">\n\
             <i class=\"icon-add\"></i><span class=\"screenreader-only\">New Question</span>\n\
             New Question\n\
           </a>\n\
           <a href=\"#\" class=\"add_question_group_link btn\" style=\"margin-left: 20px; margin-right: 20px;\">\n\
             <i class=\"icon-add\"></i><span class=\"screenreader-only\">New Question Group</span>\n\
             New Question Group\n\
           </a>\n",
    );
    if a.question_banks_enabled && a.can_read_question_banks {
        out.push_str(
            "  <a href=\"#\" class=\"find_question_link btn\">\n\
                 <i class=\"icon-search\"></i><span class=\"screenreader-only\">Find Questions</span>\n\
                 Find Questions\n\
               </a>\n",
        );
    }
    out.push_str("</div>\n</div>\n");
}

fn clean_return_to(raw: &str, base_url: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") {
        return Some(format!("{base_url}{trimmed}"));
    }
    if trimmed.starts_with(base_url) {
        let rest = &trimmed[base_url.len()..];
        if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub(super) fn render_move_handle(out: &mut String) {
    out.push_str(
        "<div class=\"move\">\n\
           <a tabindex=\"0\" class=\"draggable-handle\" role=\"button\">\n\
             <i class=\"icon-drag-handle\">\n\
               <span class=\"screenreader-only\">Move To...</span>\n\
               <span class=\"accessibility-warning screenreader-only\">This element is a more accessible alternative to drag &amp; drop reordering. Press Enter or Space to move this question.</span>\n\
             </i>\n\
           </a>\n\
         </div>\n",
    );
}

pub(super) fn render_question_teaser_blank(out: &mut String, scheme: &str, cid: i64, qid: i64) {
    render_question_teaser(out, scheme, cid, qid, None);
}

/// `_question_teaser` (past `QUIZ_QUESTIONS_DETAIL_LIMIT`, and the blank template).
pub(super) fn render_question_teaser(out: &mut String, scheme: &str, cid: i64, qid: i64, question: Option<(&QuizQuestionRow, &Value)>) {
    let (dom_id, style) = match question {
        Some((q, _)) => (q.id.to_string(), ""),
        None => ("blank".to_string(), "display: none;"),
    };
    let _ = write!(
        out,
        "<div class=\"quiz_sortable question_holder question_teaser\" id=\"question_teaser_{dom_id}\" style=\"{style}\">\n\
         <div class=\"display_question question\" id=\"question_{dom_id}\">\n",
    );
    render_move_handle(out);
    let field = |k: &str| question.and_then(|(_, qd)| qd.get(k).and_then(Value::as_str)).unwrap_or("");
    let name = super::show_page::html_escape(field("question_name"));
    // `user_content(question_text)`: no links to rewrite (checked when decoding)
    let text = field("question_text");
    let url_id = question.map_or_else(|| "%7B%7B%20id%20%7D%7D".to_string(), |(q, _)| q.id.to_string());
    let id_span = question.map(|(q, _)| q.id.to_string()).unwrap_or_default();
    let pts = match question {
        Some((_, qd)) => render_score(Some(qd.get("points_possible").and_then(Value::as_f64).unwrap_or(0.0))),
        None => "0".to_string(),
    };
    let _ = write!(
        out,
        "<div class=\"header\">\n\
           <a href=\"#\" class=\"question_name name question_teaser_link\" title=\"Click to show full question details\">{name}</a>\n\
         </div>\n\
         <div class=\"links\">\n\
           <a href=\"#\" class=\"edit_teaser_link no-hover\" title=\"Edit this Question\"><img alt=\"Edit this Question\" src=\"{img_edit}\" /></a>\n\
           <a href=\"#\" class=\"delete_question_link no-hover\" title=\"Delete this Question\"><img alt=\"Delete this Question\" src=\"{img_delete}\" /></a>\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/questions/{url_id}\" class=\"update_question_url\" tabindex=\"-1\" aria-hidden=\"true\">&nbsp;</a>\n\
         </div>\n\
         <div class=\"text\"><div class=\"teaser question_text user_content\">{text}</div></div>\n\
         <div class=\"bottom_links\">\n\
           <span class=\"id\" style=\"display: none;\">{id_span}</span>\n\
           <div class=\"question_points hidden\" style=\"display: none;\">{pts}</div>\n\
         </div>\n\
         <div class=\"clear\"></div>\n\
         </div>\n\
         </div>\n",
        img_edit = super::show_page::image_url(scheme, "edit.png"),
        img_delete = super::show_page::image_url(scheme, "delete.png"),
    );
}

pub(super) fn question_type_info(qtype: &str) -> (&'static str, &'static str, &'static str) {
    // Returns (entry_type, display_answers, answer_type)
    match qtype {
        "multiple_choice_question" | "true_false_question" => ("radio", "multiple", "select_answer"),
        "short_answer_question" => ("text_box", "single", "select_answer"),
        "essay_question" => ("textarea", "single", "text_answer"),
        "file_upload_question" => ("file", "single", "file_answer"),
        "matching_question" => ("matching", "multiple", "matching_answer"),
        "missing_word_question" => ("select", "multiple", "select_answer"),
        "numerical_question" | "calculated_question" => ("numerical_text_box", "single", "numerical_answer"),
        "multiple_answers_question" => ("checkbox", "multiple", "select_answer"),
        "fill_in_multiple_blanks_question" => ("text_box", "multiple", "select_answer"),
        "multiple_dropdowns_question" => ("select", "none", "select_answer"),
        "text_only_question" => ("none", "none", "none"),
        _ => ("", "", "select_answer"),
    }
}

pub(super) fn render_display_question(
    out: &mut String,
    cid: i64,
    qid: i64,
    question: Option<(&QuizQuestionRow, &Value)>,
    in_group: bool,
    group_id: Option<i64>,
    locks: Locks,
) {
    let is_some = question.is_some();
    let q_id_str = question
        .map(|(q, _)| q.id.to_string())
        .unwrap_or_else(|| "new".to_string());
    let anchor_id = question
        .map(|(q, _)| q.id.to_string())
        .unwrap_or_else(|| "blank".to_string());
    let url_id = question
        .map(|(q, _)| q.id.to_string())
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".to_string());
    let qtype = question
        .and_then(|(_, qd)| qd.get("question_type").and_then(Value::as_str))
        .unwrap_or("");
    let (entry_type, _disp_ans, ans_type) = question_type_info(qtype);
    // `_display_question`'s `unanswered` with no user_answer
    let unanswered = if matches!(qtype, "essay_question" | "file_upload_question") { " unanswered" } else { "" };
    let qname = question
        .and_then(|(_, qd)| qd.get("question_name").and_then(Value::as_str))
        .unwrap_or("");
    let qtext = question
        .and_then(|(_, qd)| qd.get("question_text").and_then(Value::as_str))
        .unwrap_or("");
    let text_after = question
        .and_then(|(_, qd)| qd.get("text_after_answers").and_then(Value::as_str))
        .unwrap_or("");
    let pts = question
        .and_then(|(_, qd)| qd.get("points_possible").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let pts_str = render_score(Some(pts));
    let aq_id = question
        .and_then(|(q, _)| q.assessment_question_id.map(|id| id.to_string()))
        .unwrap_or_else(|| "&nbsp;".to_string());
    let group_cls = if in_group { "group" } else { "" };
    let holder_id = if is_some { "" } else { "question_template" };
    let holder_style = if is_some { "" } else { "display: none;" };
    let gid_attr = group_id.map(|id| id.to_string()).unwrap_or_default();
    let pts_hide = if entry_type == "none" {
        "display: none;"
    } else {
        ""
    };

    let raw_qtext = question
        .and_then(|(_, qd)| {
            qd.get("__raw_question_text")
                .or_else(|| qd.get("question_text"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let raw_text_after = question
        .and_then(|(_, qd)| {
            qd.get("__raw_text_after_answers")
                .or_else(|| qd.get("text_after_answers"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let _ = write!(
        out,
        "<div role=\"region\" aria-label=\"Question\" class=\"quiz_sortable question_holder {group_cls}\" id=\"{holder_id}\" style=\"{holder_style}\" data-group-id=\"{gid_attr}\">\n\
           <div style=\"display: block; height: 1px; overflow: hidden;\">&nbsp;</div>\n\
           <a name=\"question_{anchor_id}\"></a>\n\
           <div class=\"display_question question {qtype}{unanswered} \" id=\"question_{q_id_str}\">\n"
    );
    render_move_handle(out);
    // `unless content_is_locked` / `unless points_are_locked`
    let links = if locks.content {
        String::new()
    } else {
        let delete = if locks.points {
            ""
        } else {
            "<a href=\"#\" class=\"delete_question_link no-hover\" title=\"Delete this Question\"><i class=\"icon-end standalone-icon\"><span class=\"screenreader-only\">Delete this Question</span></i></a>\n"
        };
        format!(
            "<div class=\"links\" style=\"\">\n\
             <a href=\"#\" class=\"edit_question_link no-hover\" title=\"Edit this Question\"><i class=\"icon-edit standalone-icon\"><span class=\"screenreader-only\">Edit this Question</span></i></a>\n\
             {delete}</div>\n"
        )
    };
    let _ = write!(
        out,
        "    <div class=\"header\" >\n\
               <span class=\"name question_name\" role=\"heading\" aria-level=\"2\">{}</span>\n\
               <span class=\"question_points_holder\" style=\"{pts_hide}\">\n\
                 <span class=\"points question_points\">{pts_str}</span> pts\n\
               </span>\n\
             </div>\n\
             {links}\
             <div style=\"display: none;\">\n\
               <span class=\"regrade_option\">{regrade_opt}</span>\n\
               <span class=\"regrade_disabled\">{regrade_dis}</span>\n\
               <span class=\"question_type\">{qtype}</span>\n\
               <span class=\"answer_selection_type\"></span>\n\
               <a href=\"/courses/{cid}/quizzes/{qid}/questions/{url_id}\" class=\"update_question_url\">&nbsp;</a>\n\
               <span class=\"assessment_question_id\">{aq_id}</span>\n\
             </div>\n\
             <div class=\"text\">\n\
               <div class=\"original_question_text\" style=\"display: none;\">\n\
                 <textarea disabled style=\"display: none;\" name=\"text_after_answers\" class=\"textarea_text_after_answers\">{}</textarea>\n\
                 <textarea disabled style=\"display: none;\" name=\"question_text\" class=\"textarea_question_text\">{}</textarea>\n\
               </div>\n\
               <div id=\"question_{q_id_str}_question_text\" class=\"question_text user_content\">{qtext_html}</div>\n\
               {calc_holders}\
               <div class=\"multiple_answer_sets_holder\" style=\"{answer_sets_style}\">\n\
                 Show Answers for <select class=\"blank_id_select\">{blank_options}</select>\n\
               </div>\n\
               <div class=\"answers\">\n",
        html_escape(qname),
        html_escape(raw_text_after),
        html_escape(raw_qtext),
        // `hash_get(question, :regrade_option)` (`false` prints as such)
        regrade_opt = question
            .and_then(|(_, qd)| qd.get("regrade_option"))
            .map(|v| match v {
                Value::String(s) => html_escape(s),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default(),
        regrade_dis = u8::from(
            question.and_then(|(_, qd)| qd.get("regrade_option")).and_then(Value::as_str) == Some("disabled"),
        ),
        // the answers' `blank_id`s, uniq
        blank_options = {
            let mut seen: Vec<&str> = Vec::new();
            for a in question
                .and_then(|(_, qd)| qd.get("answers").and_then(Value::as_array))
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                if let Some(b) = a.get("blank_id").and_then(Value::as_str) {
                    if !seen.contains(&b) {
                        seen.push(b);
                    }
                }
            }
            seen.iter().map(|b| format!("<option value=\"{0}\">{0}</option>", html_escape(b))).collect::<String>()
        },
        // a missing word question's answers render as a select between its texts
        qtext_html = match question {
            Some((q, qd)) if qtype == "missing_word_question" => {
                let options: String = qd
                    .get("answers")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .map(|a| {
                        format!(
                            "<option value=\"{}\" >{}</option>",
                            ruby_to_s(a.get("id")).unwrap_or_default(),
                            ruby_to_s(a.get("text")).unwrap_or_default()
                        )
                    })
                    .collect();
                format!(
                    "<span class=\"text_before_answers\">{qtext}</span>\n\
                     <select class=\"answer_select question_input\" name=\"question_{}\">\n\
                     <option value=\"\">[ Choose ]</option>\n{options}</select>\n\
                     <span class=\"text_after_answers\">{text_after}</span>",
                    q.id
                )
            }
            _ => qtext.to_string(),
        },
        calc_holders = calculated_holders(question.map(|(_, qd)| qd).filter(|_| qtype == "calculated_question")).unwrap_or_default(),
        answer_sets_style = if matches!(qtype, "multiple_dropdowns_question" | "fill_in_multiple_blanks_question") {
            ""
        } else {
            "display: none;"
        },
    );

    if let Some((q, qd)) = question {
        out.push_str("        <div class=\"answers_wrapper\">\n");
        // `question[:answers] = [] if editing && calculated_question`
        if let Some(arr) = qd.get("answers").and_then(Value::as_array).filter(|_| qtype != "calculated_question") {
            let is_matching = qtype == "matching_question";
            for ans in arr {
                render_display_answer(
                    out,
                    Some(q.id),
                    Some(ans),
                    ans_type,
                    entry_type,
                    is_matching,
                );
            }
        }
        out.push_str("        </div>\n");
    }

    out.push_str("      </div>\n      <div class=\"after_answers\">\n");
    if let Some((_, qd)) = question {
        if qtype == "matching_question" {
            let used_matches: Vec<i64> = qd
                .get("answers")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("match_id").and_then(Value::as_i64))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(matches) = qd.get("matches").and_then(Value::as_array) {
                let others: Vec<&str> = matches
                    .iter()
                    .filter(|m| {
                        m.get("match_id")
                            .and_then(Value::as_i64)
                            .is_none_or(|id| !used_matches.contains(&id))
                    })
                    .filter_map(|m| {
                        m.get("right")
                            .or_else(|| m.get("text"))
                            .and_then(Value::as_str)
                    })
                    .collect();
                if !others.is_empty() {
                    out.push_str(
                        "Other Incorrect Match Options:<ul class=\"matching_answer_incorrect_matches_list\">",
                    );
                    for m in others {
                        let _ = write!(out, "<li>{}</li>", html_escape(m));
                    }
                    out.push_str("</ul>");
                }
            }
        }
    }
    out.push_str("      </div>\n    </div>\n");

    // Question comments
    let cc = question
        .and_then(|(_, qd)| qd.get("correct_comments").and_then(Value::as_str))
        .unwrap_or("");
    let cc_html = question
        .and_then(|(_, qd)| qd.get("correct_comments_html").and_then(Value::as_str))
        .unwrap_or("");
    let ic = question
        .and_then(|(_, qd)| qd.get("incorrect_comments").and_then(Value::as_str))
        .unwrap_or("");
    let ic_html = question
        .and_then(|(_, qd)| qd.get("incorrect_comments_html").and_then(Value::as_str))
        .unwrap_or("");
    let nc = question
        .and_then(|(_, qd)| qd.get("neutral_comments").and_then(Value::as_str))
        .unwrap_or("");
    let nc_html = question
        .and_then(|(_, qd)| qd.get("neutral_comments_html").and_then(Value::as_str))
        .unwrap_or("");

    let push_qcomment = |out: &mut String,
                         cls: &str,
                         title: &str,
                         hdr_cls: &str,
                         hdr: &str,
                         txt_cls: &str,
                         html_cls: &str,
                         txt: &str,
                         html: &str| {
        // `hidden(include_style: true)`
        let hide_box = if txt.is_empty() && html.is_empty() {
            " style='display:none;'"
        } else {
            " "
        };
        let hide_txt = if !html.is_empty() {
            " style='display:none;'"
        } else {
            " "
        };
        let _ = write!(
            out,
            "<div title=\"{title}\" class=\"quiz_comment {cls}\"{hide_box}>\n\
               <div class=\"comment_top\"></div>\n\
               <div class=\"{hdr_cls} comments_header\">{hdr}</div>\n\
               <div class=\"question_comment_text {txt_cls}\"{hide_txt}>{}</div>\n\
               <div class=\"question_comment_html {html_cls}\">{html}</div>\n\
             </div>\n",
            html_escape(txt)
        );
    };
    out.push_str("    <div class=\"question_comments\">\n");
    push_qcomment(
        out,
        "question_correct_comment",
        "Students will see this comment if they get the question correct",
        "correct_comments_header",
        "Correct answer comments",
        "correct_comments",
        "correct_comments_html",
        cc,
        cc_html,
    );
    push_qcomment(
        out,
        "question_incorrect_comment",
        "Students will see this comment if they get the question wrong",
        "incorrect_comments_header",
        "Wrong answer comments",
        "incorrect_comments",
        "incorrect_comments_html",
        ic,
        ic_html,
    );
    push_qcomment(
        out,
        "question_neutral_comment",
        "Students will see this comment once they&#39;ve answered the question",
        "neutral_comments_header",
        "General answer comments",
        "neutral_comments",
        "neutral_comments_html",
        nc,
        nc_html,
    );
    out.push_str("    </div>\n    <div class=\"clear\"></div>\n  </div>\n</div>\n");
}

/// `<%= value %>`: Ruby's `to_s` of a question data value, escaped. `None`
/// where a Float would print in scientific notation.
fn ruby_to_s(v: Option<&Value>) -> Option<String> {
    Some(html_escape(&super::take_page::interpolate(v)))
}

/// QuizzesHelper#render_number retains percentage suffixes and uses
/// `%g` when a value has a scientific representation.
fn render_number_value(v: Option<&Value>) -> Option<String> {
    let raw = super::take_page::interpolate(v);
    let percent = raw.contains('%');
    let n = raw.replace('%', "").trim().parse::<f64>().unwrap_or_default();
    if raw.contains('e') || (n != 0.0 && !(1e-4..1e16).contains(&n.abs())) {
        let scientific = format!("{n:.5e}");
        let (digits, exponent) = scientific.split_once('e')?;
        let exponent: i32 = exponent.parse().ok()?;
        if !(-4..6).contains(&exponent) {
            let digits = digits.trim_end_matches('0').trim_end_matches('.');
            return Some(format!("{digits}e{exponent:+03}"));
        }
        return Some(format!("{n:.precision$}", precision = (5 - exponent) as usize)
            .trim_end_matches('0').trim_end_matches('.').to_string());
    }
    let mut output = crate::i18n::delimited("en", n.trunc() as i64);
    if let Some((_, rest)) = n.to_string().split_once('.') {
        if n < 0.0 && n > -1.0 { output.insert(0, '-'); }
        output.push('.');
        output.push_str(rest);
    }
    if percent { output.push('%'); }
    Some(output)
}

/// The calculated question's variables, formulas and possible solutions
/// (`_display_question` when editing). `None` for what isn't reproduced.
fn calculated_holders(qd: Option<&Value>) -> Option<String> {
    let Some(qd) = qd else {
        return Some(
            "<div class=\"variable_definitions_holder calculated_question_answers\" style=\"display: none;\">\n\
               <div class=\"calculated_question_answers_header\">Variables</div>\n\
               <div class=\"calculated_question_answers_content\">\n\
                 <table class=\"variable_definitions\"><thead><tr><th>Variable</th><th>Min</th><th>Max</th><th>Decimal Places</th></tr></thead><tbody></tbody></table>\n\
               </div>\n\
             </div>\n\
             <div class=\"formulas_holder calculated_question_answers\" style=\"display: none;\">\n\
               <div class=\"calculated_question_answers_header\">Formulas</div>\n\
               <div class=\"calculated_question_answers_content\"><div class=\"formulas_list\"></div></div>\n\
             </div>\n\
             <div class=\"equation_combinations_holder_holder calculated_question_answers\" style=\"display: none;\">\n\
               <div style=\"display: none;\" class=\"answer_tolerance\">0</div>\n\
               <div style=\"display: none;\" class=\"formula_decimal_places\">0</div>\n\
               <div class=\"calculated_question_answers_header\">Possible Solutions</div>\n\
               <div class=\"calculated_question_answers_content equation_combinations_holder\"><table class=\"equation_combinations\"></table></div>\n\
             </div>\n"
                .to_string(),
        );
    };
    let list = |k: &str| -> Option<Vec<Value>> {
        match qd.get(k) {
            None | Some(Value::Null) => Some(Vec::new()),
            Some(Value::Array(a)) => Some(a.clone()),
            _ => None,
        }
    };
    let get = |v: &Value, k: &str| v.get(k).filter(|x| !x.is_null()).cloned();
    let variables = list("variables")?;
    let mut var_rows = String::new();
    let mut var_heads = String::new();
    for v in &variables {
        let _ = write!(
            var_rows,
            "<tr><td class='name'>{}</td><td class='min'>{}</td><td class='max'>{}</td><td class='scale'>{}</td></tr>",
            ruby_to_s(get(v, "name").as_ref())?,
            ruby_to_s(get(v, "min").as_ref())?,
            ruby_to_s(get(v, "max").as_ref())?,
            ruby_to_s(get(v, "scale").as_ref())?,
        );
        let _ = write!(var_heads, "<th>{}</th>", ruby_to_s(get(v, "name").as_ref())?);
    }
    let mut formulas = String::new();
    for f in list("formulas")? {
        let _ = write!(formulas, "<div>{}</div>", ruby_to_s(get(&f, "formula").as_ref())?);
    }
    let mut solutions = String::new();
    for a in list("answers")? {
        let Some(Value::Array(vars)) = a.get("variables") else {
            return None;
        };
        solutions.push_str("<tr>");
        for v in vars {
            let _ = write!(solutions, "<td>{}</td>", ruby_to_s(get(v, "value").as_ref())?);
        }
        let ans = get(&a, "answer").or_else(|| get(&a, "exact"));
        let _ = write!(solutions, "<td class='final_answer'>{}</td></tr>", render_number_value(ans.as_ref())?);
    }
    let tolerance = render_number_value(Some(&get(qd, "answer_tolerance").unwrap_or(Value::from(0))))?;
    let places = ruby_to_s(Some(&get(qd, "formula_decimal_places").unwrap_or(Value::from(0))))?;
    Some(format!(
        "<div class=\"variable_definitions_holder calculated_question_answers\" style=\"\">\n\
           <div class=\"calculated_question_answers_header\">Variables</div>\n\
           <div class=\"calculated_question_answers_content\">\n\
             <table class=\"variable_definitions\"><thead><tr><th>Variable</th><th>Min</th><th>Max</th><th>Decimal Places</th></tr></thead><tbody>{var_rows}</tbody></table>\n\
           </div>\n\
         </div>\n\
         <div class=\"formulas_holder calculated_question_answers\" style=\"\">\n\
           <div class=\"calculated_question_answers_header\">Formulas</div>\n\
           <div class=\"calculated_question_answers_content\"><div class=\"formulas_list\">{formulas}</div></div>\n\
         </div>\n\
         <div class=\"equation_combinations_holder_holder calculated_question_answers\" style=\"\">\n\
           <div style=\"display: none;\" class=\"answer_tolerance\">{tolerance}</div>\n\
           <div style=\"display: none;\" class=\"formula_decimal_places\">{places}</div>\n\
           <div class=\"calculated_question_answers_header\">Possible Solutions</div>\n\
           <div class=\"calculated_question_answers_content equation_combinations_holder\"><table class=\"equation_combinations\"><thead><tr>{var_heads}<th>Answer</th></tr></thead><tbody>{solutions}</tbody></table></div>\n\
         </div>\n"
    ))
}

fn json_num_str(v: Option<&Value>, default: &str) -> String {
    match v {
        Some(Value::Number(n)) => n
            .as_f64()
            .map(|f| render_score(Some(f)))
            .unwrap_or_else(|| n.to_string()),
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => default.to_string(),
    }
}

pub(super) fn render_display_question_for_bank(
    out: &mut String,
    ctx_prefix: &str,
    bank_id: i64,
    question: Option<(i64, &Value)>,
) {
    let is_some = question.is_some();
    let q_id_str = question
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| "new".to_string());
    let anchor_id = question
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| "blank".to_string());
    let url_id = question
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".to_string());
    let qtype = question
        .and_then(|(_, qd)| qd.get("question_type").and_then(Value::as_str))
        .unwrap_or("");
    let (entry_type, _disp_ans, ans_type) = question_type_info(qtype);
    // `_display_question`'s `unanswered` with no user_answer
    let unanswered = if matches!(qtype, "essay_question" | "file_upload_question") { " unanswered" } else { "" };
    let qname = question
        .and_then(|(_, qd)| qd.get("question_name").and_then(Value::as_str))
        .unwrap_or("");
    let qtext = question
        .and_then(|(_, qd)| qd.get("question_text").and_then(Value::as_str))
        .unwrap_or("");
    let pts = question
        .and_then(|(_, qd)| qd.get("points_possible").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let pts_str = render_score(Some(pts));
    let aq_id = question
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| "&nbsp;".to_string());
    let regrade_opt = if is_some { "false" } else { "" };
    let holder_id = if is_some { "" } else { "question_template" };
    let holder_style = if is_some { "" } else { "display: none;" };
    let pts_hide = if entry_type == "none" {
        "display: none;"
    } else {
        ""
    };

    let raw_qtext = question
        .and_then(|(_, qd)| {
            qd.get("__raw_question_text")
                .or_else(|| qd.get("question_text"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let raw_text_after = question
        .and_then(|(_, qd)| {
            qd.get("__raw_text_after_answers")
                .or_else(|| qd.get("text_after_answers"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let _ = write!(
        out,
        "<div role=\"region\" aria-label=\"Question\" class=\"quiz_sortable question_holder \" id=\"{holder_id}\" style=\"{holder_style}\" data-group-id=\"\">\n\
           <div style=\"display: block; height: 1px; overflow: hidden;\">&nbsp;</div>\n\
           <a name=\"question_{anchor_id}\"></a>\n\
           <div class=\"display_question question {qtype}{unanswered} \" id=\"question_{q_id_str}\">\n"
    );
    render_move_handle(out);
    let _ = write!(
        out,
        "    <div class=\"header\" >\n\
               <span class=\"name question_name\" role=\"heading\" aria-level=\"2\">{}</span>\n\
               <span class=\"question_points_holder\" style=\"{pts_hide}\">\n\
                 <span class=\"points question_points\">{pts_str}</span> pts\n\
               </span>\n\
             </div>\n\
             <div class=\"links\" style=\"\">\n\
               <a href=\"#\" class=\"edit_question_link no-hover\" title=\"Edit this Question\"><i class=\"icon-edit standalone-icon\"><span class=\"screenreader-only\">Edit this Question</span></i></a>\n\
               <a href=\"#\" class=\"delete_question_link no-hover\" title=\"Delete this Question\"><i class=\"icon-end standalone-icon\"><span class=\"screenreader-only\">Delete this Question</span></i></a>\n\
             </div>\n\
             <div style=\"display: none;\">\n\
               <span class=\"regrade_option\">{regrade_opt}</span>\n\
               <span class=\"regrade_disabled\">0</span>\n\
               <span class=\"question_type\">{qtype}</span>\n\
               <span class=\"answer_selection_type\"></span>\n\
               <a href=\"{ctx_prefix}/question_banks/{bank_id}/assessment_questions/{url_id}\" class=\"update_question_url\" tabindex=\"-1\" aria-hidden=\"true\">&nbsp;</a>\n\
               <span class=\"assessment_question_id\">{aq_id}</span>\n\
             </div>\n\
             <div class=\"text\">\n\
               <div class=\"original_question_text\" style=\"display: none;\">\n\
                 <textarea disabled style=\"display: none;\" name=\"text_after_answers\" class=\"textarea_text_after_answers\">{}</textarea>\n\
                 <textarea disabled style=\"display: none;\" name=\"question_text\" class=\"textarea_question_text\">{}</textarea>\n\
               </div>\n\
               <div id=\"question_{q_id_str}_question_text\" class=\"question_text user_content\">{qtext}</div>\n\
               {calc_holders}\
               <div class=\"multiple_answer_sets_holder\" style=\"{answer_sets_style}\">\n\
                 Show Answers for <select class=\"blank_id_select\">{blank_options}</select>\n\
               </div>\n\
               <div class=\"answers\">\n",
        html_escape(qname),
        html_escape(raw_text_after),
        html_escape(raw_qtext),
        calc_holders = calculated_holders(question.map(|(_, qd)| qd).filter(|_| qtype == "calculated_question")).unwrap_or_default(),
        answer_sets_style = if matches!(qtype, "multiple_dropdowns_question" | "fill_in_multiple_blanks_question") {
            ""
        } else {
            "display: none;"
        },
        blank_options = {
            let mut seen: Vec<&str> = Vec::new();
            for a in question
                .and_then(|(_, qd)| qd.get("answers").and_then(Value::as_array))
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                if let Some(b) = a.get("blank_id").and_then(Value::as_str) {
                    if !seen.contains(&b) {
                        seen.push(b);
                    }
                }
            }
            seen.iter().map(|b| format!("<option value=\"{0}\">{0}</option>", html_escape(b))).collect::<String>()
        },
    );
    if let Some((qid, qd)) = question {
        out.push_str("        <div class=\"answers_wrapper\">\n");
        if let Some(arr) = qd.get("answers").and_then(Value::as_array).filter(|_| qtype != "calculated_question") {
            let is_matching = qtype == "matching_question";
            for ans in arr {
                render_display_answer(out, Some(qid), Some(ans), ans_type, entry_type, is_matching);
            }
        }
        out.push_str("        </div>\n");
    }
    out.push_str("      </div>\n      <div class=\"after_answers\"></div>\n    </div>\n");
    let cc = question.and_then(|(_, qd)| qd.get("correct_comments").and_then(Value::as_str)).unwrap_or("");
    let cc_html = question.and_then(|(_, qd)| qd.get("correct_comments_html").and_then(Value::as_str)).unwrap_or("");
    let ic = question.and_then(|(_, qd)| qd.get("incorrect_comments").and_then(Value::as_str)).unwrap_or("");
    let ic_html = question.and_then(|(_, qd)| qd.get("incorrect_comments_html").and_then(Value::as_str)).unwrap_or("");
    let nc = question.and_then(|(_, qd)| qd.get("neutral_comments").and_then(Value::as_str)).unwrap_or("");
    let nc_html = question.and_then(|(_, qd)| qd.get("neutral_comments_html").and_then(Value::as_str)).unwrap_or("");
    let push_qcomment = |out: &mut String, cls: &str, title: &str, hdr_cls: &str, hdr: &str, txt_cls: &str, html_cls: &str, txt: &str, html: &str| {
        let hide_box = if txt.is_empty() && html.is_empty() { " style='display:none;'" } else { " " };
        let hide_txt = if !html.is_empty() { " style='display:none;'" } else { " " };
        let _ = write!(
            out,
            "<div title=\"{title}\" class=\"quiz_comment {cls}\"{hide_box}>\n\
               <div class=\"comment_top\"></div>\n\
               <div class=\"{hdr_cls} comments_header\">{hdr}</div>\n\
               <div class=\"question_comment_text {txt_cls}\"{hide_txt}>{}</div>\n\
               <div class=\"question_comment_html {html_cls}\">{html}</div>\n\
             </div>\n",
            html_escape(txt)
        );
    };
    out.push_str("    <div class=\"question_comments\">\n");
    push_qcomment(out, "question_correct_comment", "Students will see this comment if they get the question correct", "correct_comments_header", "Correct answer comments", "correct_comments", "correct_comments_html", cc, cc_html);
    push_qcomment(out, "question_incorrect_comment", "Students will see this comment if they get the question wrong", "incorrect_comments_header", "Wrong answer comments", "incorrect_comments", "incorrect_comments_html", ic, ic_html);
    push_qcomment(out, "question_neutral_comment", "Students will see this comment once they&#39;ve answered the question", "neutral_comments_header", "General answer comments", "neutral_comments", "neutral_comments_html", nc, nc_html);
    out.push_str(
        "    </div>\n\
         <div class=\"bottom_links\">\n\
           <a href=\"#\" class=\"move_question_link\">move/copy question to another bank</a>\n\
         </div>\n\
         <div class=\"clear\"></div>\n  </div>\n</div>\n",
    );
}

pub(super) fn render_display_answer(
    out: &mut String,
    question_id: Option<i64>,
    answer: Option<&Value>,
    answer_type: &str,
    entry_type: &str,
    is_matching: bool,
) {
    let ans_id = answer
        .and_then(|a| a.get("id"))
        .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)));
    let ans_id_attr = ans_id.as_deref().unwrap_or("template");
    let ans_id_span = ans_id.as_deref().unwrap_or("");
    let qid_str = question_id.map(|id| id.to_string()).unwrap_or_default();
    let weight = answer
        .and_then(|a| a.get("weight"))
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(0.0);
    let correct = answer.is_some() && !is_matching && (weight - 100.0).abs() < f64::EPSILON;
    let correct_cls = if correct { "correct_answer" } else { "" };
    let text = answer
        .and_then(|a| a.get("text").and_then(Value::as_str))
        .unwrap_or("");
    let html = answer
        .and_then(|a| a.get("html").and_then(Value::as_str))
        .unwrap_or("");
    let left = answer
        .and_then(|a| a.get("left").or_else(|| a.get("text")).and_then(Value::as_str))
        .unwrap_or("");
    let left_html = answer
        .and_then(|a| a.get("left_html").or_else(|| a.get("html")).and_then(Value::as_str))
        .unwrap_or("");
    let right = answer
        .and_then(|a| a.get("right").and_then(Value::as_str))
        .unwrap_or("");
    let comments = answer
        .and_then(|a| a.get("comments").and_then(Value::as_str))
        .unwrap_or("");
    let comments_html = answer
        .and_then(|a| a.get("comments_html").and_then(Value::as_str))
        .unwrap_or("");
    let blank_id = answer
        .and_then(|a| a.get("blank_id").and_then(Value::as_str))
        .unwrap_or("");
    let blank_id_span = if blank_id.is_empty() { "none" } else { blank_id };
    let match_id = answer
        .and_then(|a| a.get("match_id"))
        .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
        .unwrap_or_default();
    let num_type_raw = answer
        .and_then(|a| a.get("numerical_answer_type").and_then(Value::as_str))
        .unwrap_or("exact_answer");
    let number_type = if answer_type == "numerical_answer" {
        match num_type_raw {
            "exact_answer" => "exact",
            "precision_answer" => "precision",
            _ => "range",
        }
    } else {
        ""
    };

    let style_hide = if answer.is_some() { "" } else { "display: none;" };
    // `answer_title(text, selected, correct, show_correct_answers)`: editing shows
    // the correct answers (matching answers use `matching_answer_title`)
    let answer_title = if is_matching { String::new() } else { super::history_page::answer_title_attr(text, false, correct, true) };
    let sel_hide = if answer_type == "select_answer" {
        " "
    } else {
        " style='display:none;'"
    };
    let short_hide = if answer_type == "short_answer" {
        " "
    } else {
        " style='display:none;'"
    };
    let match_hide = if answer_type == "matching_answer" {
        " "
    } else {
        " style='display:none;'"
    };
    let exact_hide = if number_type == "exact" {
        " "
    } else {
        " style='display:none;'"
    };
    let prec_hide = if number_type == "precision" {
        " "
    } else {
        " style='display:none;'"
    };
    let range_hide = if number_type == "range" {
        " "
    } else {
        " style='display:none;'"
    };
    let text_hide = if !html.is_empty() {
        " style='display:none;'"
    } else {
        " "
    };
    let left_hide = if !left_html.is_empty() {
        " style='display:none;'"
    } else {
        " "
    };
    let left_html_hide = if left_html.is_empty() {
        " style='display:none;'"
    } else {
        " "
    };
    // `comment_get(answer, :comments)`: the `comments_html` when the key is there
    // (even blank, which Ruby treats as present), else the escaped `comments`
    let comment_text = match answer.and_then(|a| a.get("comments_html")) {
        Some(Value::String(h)) => h.clone(),
        _ => html_escape(comments),
    };
    let has_comment = !comments_html.is_empty() || !comment_text.is_empty();
    let comment_empty = if has_comment { "" } else { "empty" };
    let comment_txt_hide = if !comments_html.is_empty() {
        " style='display:none;'"
    } else {
        " "
    };

    let _ = write!(
        out,
        "<div class=\"answer answer_for_{blank_id} {correct_cls}\" id=\"answer_{ans_id_attr}\" style=\"{style_hide}\"{answer_title}>\n\
           <span class='hidden id'>{ans_id_span}</span>\n\
           <div class=\"select_answer answer_type\"{sel_hide}>\n"
    );
    if entry_type == "radio" || entry_type == "checkbox" {
        let _ = write!(
            out,
            "    <input id=\"answer-{ans_id_span}\" name=\"question-{qid_str}\" type=\"{entry_type}\" class=\"question_input\" aria-disabled=\"true\" disabled />&nbsp;\n"
        );
    }
    let _ = write!(
        out,
        "    <label for=\"answer-{ans_id_span}\">\n\
               <div class=\"answer_text\"{text_hide}>{}</div>\n\
               <div class=\"answer_html\">{html}</div>\n\
             </label>\n\
           </div>\n\
           <div class=\"answer_type short_answer\"{short_hide}>\n\
             <input name=\"answer_text\" type=\"text\" style=\"width: 200px; margin-bottom: 5px; color: #000;\" disabled=\"true\" value=\"{}\"/>\n\
           </div>\n\
           <div class=\"answer_match matching_answer answer_type\"{match_hide}>\n\
             <div class=\"answer_match_left\"{left_hide}>{}</div>\n\
             <div class=\"answer_match_left_html\"{left_html_hide}>{left_html}</div>\n\
             <div class=\"answer_match_middle\">&nbsp;</div>\n\
             <div class=\"answer_match_right\"><span class=\"correct_answer\">{}</span></div>\n\
             <div class=\"clear\"></div>\n\
           </div>\n\
           <div style=\"display: none;\">\n\
             <span class=\"numerical_answer_type\">{num_type_raw}</span>\n\
             <span class=\"blank_id\">{blank_id_span}</span>\n\
             <span class=\"question_id\">{qid_str}</span>\n\
             <span class=\"id\">{ans_id_span}</span>\n\
             <span class=\"match_id\">{match_id}</span>\n\
           </div>\n\
           <div class=\"numerical_exact_answer answer_type\"{exact_hide}>\n\
             <span class=\"answer_exact\">{}</span> (with margin: <span class=\"answer_error_margin\">{}</span>)\n\
           </div>\n\
           <div class=\"numerical_precision_answer answer_type\"{prec_hide}>\n\
             <span class=\"answer_approximate\">{}</span> (with precision: <span class=\"answer_precision\">{}</span>)\n\
           </div>\n\
           <div class=\"numerical_range_answer answer_type\"{range_hide}>\n\
             Between <span class=\"answer_range_start\">{}</span> and <span class=\"answer_range_end\">{}</span>\n\
           </div>\n\
           <div class=\"numerical_range_answer answer_type\" style='display:none;'>\n\
             <span class=\"answer_equation\"></span>\n\
             <span class=\"margin\" style=\"display: none;\">margin of error <span style=\"font-size: 0.8em;\">+/-</span> <span class=\"answer_tolerance\"></span></span>\n\
           </div>\n\
           <span class=\"answer_weight\" style=\"display: none;\">{}</span>\n\
           <div class=\"quiz_comment {comment_empty}\">\n\
             <div class=\"answer_comment\"{comment_txt_hide}>{}</div>\n\
             <div class=\"answer_comment_html\">{comments_html}</div>\n\
           </div>\n\
           <div class=\"clear\"></div>\n\
         </div>\n\
         <div class=\"clear\"></div>\n",
        html_escape(text),
        html_escape(text),
        html_escape(left),
        html_escape(right),
        json_num_str(answer.and_then(|a| a.get("exact")), "0"),
        json_num_str(answer.and_then(|a| a.get("margin")), "0"),
        json_num_str(answer.and_then(|a| a.get("approximate")), "0"),
        json_num_str(answer.and_then(|a| a.get("precision")), "10"),
        json_num_str(answer.and_then(|a| a.get("start")), "0"),
        json_num_str(answer.and_then(|a| a.get("end")), "0"),
        render_score(Some(weight)),
        comment_text,
    );
}

pub(super) fn render_question_group(
    out: &mut String,
    cid: i64,
    qid: i64,
    group: Option<&QuizGroupRow>,
    gqs: &[(&QuizQuestionRow, &Value)],
    can_read_banks: bool,
    csrf: &str,
    locks: Locks,
    bank: Option<&(i64, Option<String>, String, i64, i64)>,
) {
    // the edit inputs' `value='\1'` is Ruby's octal escape (U+0001), not a backreference
    let ro = if locks.points { "readonly" } else { "" };
    let group_links = if locks.content {
        String::new()
    } else {
        let delete = if locks.points {
            ""
        } else {
            "<a href=\"#\" class=\"delete_group_link group_display no-hover\" title=\"Delete Group\"><i class=\"icon-trash standalone-icon\"><span class=\"screenreader-only\">Delete Group</span></i></a>\n"
        };
        format!(
            "<div style=\"float: right;\" class=\"links\">\n\
             <span class=\"local_group_links\">\n\
             <a href=\"#\" class=\"collapse_link group_display no-hover\" title=\"Collapse Group\"><i class=\"icon-arrow-up standalone-icon\"><span class=\"screenreader-only\">Collapse Group</span></i></a>\n\
             <a href=\"#\" class=\"expand_link group_display hidden no-hover\" title=\"Expand Group\"><i class=\"icon-arrow-down standalone-icon\"><span class=\"screenreader-only\">Expand Group</span></i></a>\n\
             <a href=\"#\" class=\"add_question_link group_display no-hover\" title=\"Add Question to this Group\"><i class=\"icon-add standalone-icon\"><span class=\"screenreader-only\">Add Question to this Group</span></i></a>\n\
             </span>\n\
             <a href=\"#\" class=\"edit_group_link group_display no-hover\" title=\"Edit Group Details\"><i class=\"icon-edit standalone-icon\"><span class=\"screenreader-only\">Edit Group Details</span></i></a>\n\
             {delete}</div>\n"
        )
    };
    let is_some = group.is_some();
    let gid_attr = group
        .map(|g| g.id.to_string())
        .unwrap_or_else(|| "template".to_string());
    let gid_new = group
        .map(|g| g.id.to_string())
        .unwrap_or_else(|| "new".to_string());
    let gid_url = group
        .map(|g| g.id.to_string())
        // `context_url(..., "{{ id }}")` escapes the placeholder
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".to_string());
    let name = group
        .and_then(|g| g.name.as_deref())
        .unwrap_or("Group");
    let pick_count = group.and_then(|g| g.pick_count).unwrap_or(1);
    let qpts = render_score(Some(group.and_then(|g| g.question_points).unwrap_or(1.0)));
    // `<%= roles_stuff %>` is an escaped string, so its quotes come out as `&quot;`
    let role_attr = if is_some {
        " role=&quot;region&quot; aria-label=&quot;Question Group&quot;"
    } else {
        ""
    };
    let hide_style = if is_some { "" } else { "display: none;" };
    let bank_cls = if bank.is_some() { "question_bank_top" } else { "" };
    let bank_count = bank.map(|b| format!("data-bank_question_count=\"{}\"", b.4)).unwrap_or_default();

    let _ = write!(
        out,
        "<div{role_attr} class=\"quiz_sortable group_top {bank_cls}\" style=\"{hide_style}\" id=\"group_top_{gid_attr}\"\n  {bank_count}\n>\n\
         <form class=\"quiz_group_form\" action=\"/courses/{cid}/quizzes/{qid}/groups\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{}\n",
        csrf_input(csrf)
    );
    render_move_handle(out);
    let _ = write!(
        out,
        "<div class=\"pull-left\">\n\
           <input type=\"hidden\" name=\"quiz_group[assessment_question_bank_id]\" class=\"bank_id\"/>\n\
           <h2 class=\"group_display name\">{}</h2>\n\
           <input name=\"quiz_group[name]\" aria-label=Group Name type=\"text\" value=\"Group Name\" class=\"group_edit\" value=\"{}\"/>\n\
           <span class=\"group_display\">\n\
             Pick <span class=\"pick_count\">{pick_count}</span> questions, <span class=\"question_points\">{qpts}</span> pts per question\n\
           </span>\n\
           <span class=\"group_edit form-control\">\n\
             Pick <span class='form-control questions_number_container'><input name='quiz_group[pick_count]' class='form-control__input questions_number' aria-describedby='questions_number_message_{gid_new}' aria-label='Number of Questions' type='text' style='width: 20px;' value='\u{1}' {ro}/></span> questions, <span class='form-control question_points_container'><input name='quiz_group[question_points]' class='form-control__input question_points float_value' aria-describedby='question_points_message_{gid_new}' aria-label='Points per Question' type='text' style='width: 20px;' value='\u{1}' {ro}/></span> pts per question\n\
             <span style=\"margin-bottom: 10px\" class=\"form-control__message input-message__container questions_number_message_container hidden\">\n\
               <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
               <span id=\"questions_number_message_{gid_new}\" class=\"input-message__text\"></span>\n\
             </span>\n\
             <span style=\"margin-bottom: 10px\" class=\"form-control__message input-message__container question_points_message_container hidden\">\n\
               <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
               <span id=\"question_points_message_{gid_new}\" class=\"input-message__text\"></span>\n\
             </span>\n\
           </span>\n",
        html_escape(name),
        html_escape(name),
    );
    if !is_some && can_read_banks {
        out.push_str(
            "  <div class=\"group_edit\">\n\
                 <a href=\"#\" class=\"icon-search find_bank_link\">Link to a Question Bank</a>\n\
               </div>\n",
        );
    }
    let _ = write!(
        out,
        "</div>\n\
         {group_links}\
         <div class=\"clear\"></div>\n\
         <div class=\"button-container\">\n\
           <button type=\"button\" class=\"group_edit cancel_button btn btn-small\"/>Cancel</button>\n\
           <button type=\"submit\" class=\"group_edit submit_button btn btn-small btn-primary\">Update</button>\n\
         </div>\n\
         <div style=\"display: none;\">\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/groups/{gid_url}\" class=\"update_group_url\">&nbsp;</a>\n\
           <a href=\"/api/v1/courses/{cid}/quizzes/{qid}/groups/{gid_url}/reorder\" class=\"reorder_group_questions_url\">&nbsp;</a>\n\
         </div>\n\
         </form>\n\
         </div>\n"
    );
    if let Some((bid, title, ctype, cctx, _)) = bank {
        let plural = match ctype.as_str() {
            "Course" => "courses",
            "Account" => "accounts",
            _ => "",
        };
        let t = html_escape(title.as_deref().unwrap_or(""));
        let _ = write!(
            out,
            "<div class=\"assessment_question_bank\" style=\"\">Questions will be pulled from the bank:\n\
               <a href=\"/{plural}/{cctx}/question_banks/{bid}\" class=\"bank_name bank_name_link\" style=\"font-weight: bold; \">{t}</a>\n\
               <span class=\"bank_name\" style=\"font-weight: bold; display: none;\">{t}</span>\n\
             </div>\n"
        );
    }
    if !is_some {
        out.push_str(
            "<div class=\"assessment_question_bank\" style=\"display: none;\">Questions will be pulled from the bank:\n\
               <a href=\"/{{ context_type_string }}/{{ context_id }}/question_banks/{{ bank_id }}\" class=\"bank_name bank_name_link\" style=\"font-weight: bold; display: none;\"></a>\n\
               <span class=\"bank_name\" style=\"font-weight: bold; \"></span>\n\
             </div>\n",
        );
    }
    let _ = write!(
        out,
        "<div class=\"insufficient_count_warning\" id=\"insufficient_count_warning_{gid_attr}\" style=\"display: none;\">\n\
           <i class=\"icon-warning\"></i>\n\
           This question group is set to pick more questions than are available.\n\
         </div>\n"
    );
    if let Some(g) = group {
        for (q, qd) in gqs {
            render_display_question(out, cid, qid, Some((q, qd)), true, Some(g.id), locks);
        }
    }
    let bot_id = if is_some { "" } else { "group_bottom_template" };
    let _ = write!(
        out,
        "<div class=\"group_bottom\" style=\"{hide_style}\" id=\"{bot_id}\">&nbsp;</div>\n"
    );
}

pub(super) fn render_form_answer_template(out: &mut String, scheme: &str) {
    out.push_str(&r##"<div class="answer" id="form_answer_template" style="display: none; _width: 100%;">
  <table style="width: 100%; position: relative; _height: 10px; min-height: 10px;">
    <tr>
      <td class="answer_select" style="width: 30px;">
        <div style="width: 30px;" class="answer_box">
          <button class="select_answer_link no-hover" title="Click to set this answer as correct" style="border: none; padding: 0; background: none">
            <span class="selectAsCorrectAnswerId screenreader-only"></span>
            <img class="answer_image" alt="Click to set this answer as correct" src="/images/blank_answer.png" />
          </button><br/>
          <span class="answer_weight"><input class="float_value" type="text" style="width: 25px;" aria-label="Answer Weight" name="answer_weight"/>%</span>
        </div>
      </td><td>
        <div class="select_answer answer_type">
          <label for="answer_text"><b>Possible Answer</b></label>
          <input type="text" class="disabled_answer" style="width: 200px;" name="answer_text" aria-label="Possible Answer" placeholder="Answer Text" />
          <input type="hidden" name="answer_html"/>
          <span class="answer_html" style="display:inline-block;width:100%;"></span>
        </div>
        <div class="fixed_answer answer_type">
          <b class="answer_text" tabindex="0"></b>
        </div>
        <div class="short_answer answer_type">
          <label class="short_answer_header" for="answer_text"><b>Possible Answer</b></label>
          <input type="text" name="answer_text" aria-label="Possible Answer" placeholder="Answer Text"/>
        </div>
        <div class="matching_answer answer_match answer_type">
          <div class="answer_match_left">
            <input type="text" style="width: 85%;" name="answer_match_left" placeholder="Matching left side" aria-label="Matching left side"/>
          </div>
          <input type="hidden" name="answer_match_left_html"/>
          <div class="answer_match_left_html"></div>
          <div class="answer_match_middle">&nbsp;</div>
          <div class="answer_match_right">
            <input type="text" style="width: 95%;" name="answer_match_right" placeholder="Matching right side" aria-label="Matching right side"/>
          </div>
          <div class="clear"></div>
        </div>
        <div class="numerical_answer answer_type">
          <select style="font-weight: bold;" class="numerical_answer_type" name="numerical_answer_type" aria-label="Numerical Answer">
            <option value="exact_answer">Exact Answer:</option>
            <option value="range_answer">Answer in the Range:</option>
            <option value="precision_answer">Answer with Precision:</option>
          </select>
          <span class="exact_answer numerical_answer_text">
            <input class="float_value long" type="text" style="width: 50px;" name="answer_exact" aria-label="exact answer"/> with error margin <input class="float_value long" type="text" style="width: 70px;" name="answer_error_margin" aria-label="error margin"/>
          </span>
          <span class="range_answer numerical_answer_text">
            between <input class="float_value long" type="text" style="width: 50px;" name="answer_range_start" aria-label="range start"/> and <input class="float_value long" type="text" style="width: 50px;" name="answer_range_end" aria-label="range end"/>
          </span>
          <span class="precision_answer numerical_answer_text">
            <input class="float_value precision" type="text" style="width: 50px;" name="answer_approximate" aria-label="exact answer"/> with precision <input class="precision_value" type="text" style="width: 50px;" name="answer_precision" aria-label="precision" title="number between 1 and 16 inclusive"/>
          </span>
        </div>
        <div style="display: none;">
          <span class="blank_id">&nbsp;</span>
          <span class="id">&nbsp;</span>
          <span class="match_id">&nbsp;</span>
        </div>
      </td><td style="vertical-align: top; padding-top: 0.5em; text-align: right; width: 40px;">
        <div class="question_actions">
          <a href="#" class="edit_html" title="Toggle editing answer text as HTML">
            <i class="icon-edit standalone-icon"></i>
            <span class="editAnswerId screenreader-only"></span>
            <span class="screenreader-only">Toggle editing answer text as HTML</span>
          </a>
          <a href="#" class="delete_answer_link" title="Delete this Answer">
            <i class="icon-trash standalone-icon"></i>
            <span class="deleteAnswerId screenreader-only"></span>
            <span class="screenreader-only">Delete this Answer</span>
          </a>
        </div>
      </td>
    </tr>
    <tr>
      <td colspan="3">
       <div class="answer_comments comment empty" tabindex="0">
        <div class="comment_top"></div>
         <span class="comment_focus" title="Click to enter comments, if the student chooses this answer" tabindex="-1">
           <span class="ellipsis" aria-hidden="true">...</span>
           <i class="icon-edit standalone-icon"></i>
           <span class="commentAnswerId screenreader-only"></span>
           <span class="screenreader-only">Click to enter comments, if the student chooses this answer</span>
         </span>
          <span id="comments_header" class="details">Comments, if the student chooses this answer:</span>
          <input type="hidden" name="answer_comment_html" />
          <div class="answer_comment_html comment_html"></div>
        </div>
      </td>
    </tr>
  </table>
</div>
"##
        .replace("/images/blank_answer.png", &super::show_page::image_url(scheme, "blank_answer.png")),
    );
}

pub(super) fn render_form_question_template(out: &mut String, locks: Locks, max_combinations: &str) {
    out.push_str(&
r##"<form id="question_form_template" class="question_form" style="display: none;">
<div class="question">
  <div class="header" style="background-color: transparent;">
    <input type="text" style="width: 120px;" name="question_name" aria-label="Question name"/>
    <input type="hidden" name="regrade_disabled" value="" />
    <select class="question_type" name="question_type" aria-label="Question type">
      <option value="multiple_choice_question">Multiple Choice</option>
      <option value="true_false_question">True/False</option>
      <option value="short_answer_question">Fill In the Blank</option>
      <option value="fill_in_multiple_blanks_question">Fill In Multiple Blanks</option>
      <option value="multiple_answers_question">Multiple Answers</option>
      <option value="multiple_dropdowns_question">Multiple Dropdowns</option>
      <option value="matching_question">Matching</option>
      <option value="numerical_question">Numerical Answer</option>
      <option value="calculated_question">Formula Question</option>
      <option value="missing_word_question" class="missing_word">Missing Word</option>
      <option value="essay_question">Essay Question</option>
      <option value="file_upload_question">File Upload Question</option>
      <option value="text_only_question">Text (no question)</option>
    </select>
    <div class="question_points_holder form-control form-control--right-aligned">
      <div class="form-control__wrapper">
        <label for="question_points" class="form-control__label" style="padding-left: 20px;">pts:</label>
        <input aria-describedby="question_points_message" class="float_value form-control__input" id="question_points" type="text" style="width: 25px; min-width: 0;" name="question_points" aria-label="Question point value" READONLY_MARK/>
      </div>
      <div class="form-control__message input-message__container hidden" style="padding-left: 20px;">
        <i class="input-message__icon icon-warning icon-Solid" aria-hidden="true"></i>
        <span id="question_points_message" class="input-message__text"></span>
      </div>
    </div>
  </div>
  <div class="links"></div>
  <div class="clear"></div>
  <div class="text">
    <div tabindex="0" class="multiple_choice_question_survey_quiz_explanation explanation subheader">Enter your question and multiple answers.</div>
    <div tabindex="0" class="true_false_question_survey_quiz_explanation explanation subheader">Enter your question text.</div>
    <div tabindex="0" class="short_answer_question_survey_quiz_explanation explanation subheader">Enter your question text.  
Students will see the question followed by a small text box to type their answer.</div>
    <div tabindex="0" class="fill_in_multiple_blanks_question_survey_quiz_explanation explanation subheader">Enter your question, specifying where each blank should go. Students must type answers into text boxes at each blank.</div>
    <div tabindex="0" class="multiple_answers_question_survey_quiz_explanation explanation subheader">This question will show a checkbox next to each answer.</div>
    <div tabindex="0" class="multiple_dropdowns_question_survey_quiz_explanation explanation subheader">Enter your question, specifying where each dropdown should go.  Then define possible answers for each dropdown.</div>
    <div tabindex="0" class="missing_word_question_survey_quiz_explanation explanation subheader">Define text to go before and after the dropdown and build a set of possible answers.</div>
    <div tabindex="0" class="multiple_choice_question_explanation explanation subheader">Enter your question and multiple answers, then select the one correct answer.</div>
    <div tabindex="0" class="true_false_question_explanation explanation subheader">Enter your question text, then select if True or False is the correct answer.</div>
    <div tabindex="0" class="short_answer_question_explanation explanation subheader">
      Enter your question text, then define all possible correct answers for the blank.<br/>
Students will see the question followed by a small text box to type their answer.
    </div>
    <div tabindex="0" class="fill_in_multiple_blanks_question_explanation explanation subheader">Enter your question, specifying where each blank should go.  Then define the possible correct answer for each blank.  Students must type correct answers into text boxes at each blank.</div>
    <div tabindex="0" class="multiple_answers_question_explanation explanation subheader">This question will show a checkbox next to each answer, and the student must select ALL the answers you mark as correct.</div>
    <div tabindex="0" class="multiple_dropdowns_question_explanation explanation subheader">Enter your question, specifying where each dropdown should go.  Then define possible answers for each dropdown, with one correct answer per dropdown.</div>
    <div tabindex="0" class="matching_question_explanation explanation subheader">Build pairs of matching values.  Students will see values on the left and have to select the matching value on the right from a dropdown.  Multiple rows can have the same answer, and you can add additional distractors to the right side.</div>
    <div tabindex="0" class="numerical_question_explanation explanation subheader">Define the correct answer as any number within a range, or a number plus or minus some error margin.  Student will be given an empty text box to type their numerical answer.</div>
    <div tabindex="0" class="calculated_question_explanation explanation subheader">Enter your question, build a formula, and generate a set of possible answer combinations.  Students will see the question with a randomly selected set of variables filled in and have to type the correct numerical answer.</div>
    <div tabindex="0" class="missing_word_question_explanation explanation subheader">Define text to go before and after the dropdown.  Build a set of possible answers and select one correct answer.</div>
    <div tabindex="0" class="essay_question_explanation explanation subheader">Students will be given a text field to compose their answer.</div>
    <div tabindex="0" class="file_upload_question_explanation explanation subheader">Students will be able to upload a file for their answer.</div>
    <div tabindex="0" class="text_only_question_explanation explanation subheader">This &quot;question&quot; will not be scored, but can be useful for introducing a set of related questions.</div>
    <b class="question_header">Question:</b>
    <div tabindex="0" class="equation_header">
      <div class="equation_subheader">
        You can define variables by typing variable names surrounded by brackets<br/>
        (i.e. &quot;What is 5 plus [x]?&quot;)
        <a href="#" class="help_with_equations_link">Need help?</a>
      </div>
    </div>
    <div tabindex="0" class="multi_answer_sets multi_answer_sets_subheader">
      In the box below, every place you want to show an answer box, type a reference word (no spaces) surrounded by brackets<br/>
      (i.e. &quot;Roses are [color1], violets are [color2]&quot;)
    </div>
    <div class="form-control question-text" style="text-align: center;">
      <div id="#question_text_message">
        <textarea style="width: 90%; height: 120px;" class="question_content form-control__input" name="question_text" aria-describedby="question_text_message"></textarea>
      </div>
      <div class="form-control__message input-message__container input-message__container--with-bottom-margin hidden">
        <i class="input-message__icon icon-warning icon-Solid" aria-hidden="true"></i>
        <span id="question_text_message" class="input-message__text"></span>
      </div>
    </div>
    <b tabindex="0" role="heading" class="answers_header">Answers:</b>
    <div id="answers_warning_alert_box" class="alert alert hidden answers_warning">
      <i class="icon-warning" aria-hidden="true"></i>
      <span class="screenreader-only">Form data is invalid. Please correct the following errors and resubmit.</span>
      <span class="answers_warning_message"></span>
    </div>
    <div style="display: none;">
      <select class="answer_selection_type" name="answer_selection_type">
        <option value="single_answer">Only One Correct Answer</option>
        <option value="multiple_answer">Students Select Multiple Answers</option>
      </select>
    </div>
    <div class="multi_answer_sets">
      Show Possible Answers for <select class='blank_id_select' aria-label='Show Possible Answers for'></select>
    </div>
    <div class="equation_answers">
      <div class="clear"></div>
      <div class="equation_header variables_specified">
        Variable Definitions
        <div class="equation_subheader">Once you have entered your variables above, you should see them listed here.  You can specify the range of possible values for each variable below.</div>
      </div>
      <div class="equation_content variables_specified">
        <table class="variables">
          <thead>
            <tr>
              <th id='equation_var_name'>Variable</th>
              <th id='equation_var_minimum'>Min</th>
              <th id='equation_var_maximum'>Max</th>
              <th id='equation_var_precision'>Decimal Places</th>
              <th>Example Value<div><button type="button" class="btn btn-small recompute_variables">Recompute</button></div></th>
            </tr>
          </thead>
          <tbody></tbody>
        </table>
      </div>
      <div class="equation_header variables_specified">
        Formula Definition
        <div class="equation_subheader">Next you&#39;ll need to write the formula or formulas used to compute the correct answer.  Just use the same variable names listed above.</div>
      </div>
      <div class="equation_content variables_specified">
        <input type="text" class="supercalc" style="width: 300px;"/>
      </div>
      <div class="equation_header variables_specified formulas_specified">
        Generate Possible Solutions
        <div class="equation_subheader">Finally, build as many variable-solution combinations as you need for your quiz.</div>
      </div>
      <div class="equation_content variables_specified formulas_specified">
        <label class="screenreader-only" for="combinations_input">Possible combination count</label>
        Offer <input id="combinations_input" type="text" class="combination_count combinations_option" style="width: 30px;"/> possible value combinations (max MAX_COMBINATIONS_MARK)
        <br/>
        <label class="screenreader-only" for="tolerance_input">Tolerance value</label>
        allow an error margin of +/- <input id="tolerance_input" type="text" placeholder="2.0 or 10%" class="float_value percentage combination_answer_tolerance" style="width: 30px;" value="0"/>
        <button type="button" class="btn compute_combinations combinations_option">Generate</button>
      </div>
      <div class="formulas_specified combinations_holder">
        <table class="combinations"><thead><tr></tr></thead><tbody></tbody></table>
      </div>
    </div>
    <div class="form_answers"></div>
    <div style="text-align: right;" class="add_answer">
      <a href="#" class="add_answer_link icon-add">Add Another Answer</a>
    </div>
    <div class="matching_answer_incorrect_matches_holder" style="margin-top: 15px;">
      <b id="distractor_label">Additional Match Possibilities (distractors):</b>
      <div id="distractor_instructions" style="font-size: 0.8em;">type each distractor on its own line</div>
      <div style="text-align: center;">
        <textarea style="width: 90%; height: 50px;" aria-labelledby="distractor_label" aria-describedby="distractor_instructions" name="matching_answer_incorrect_matches"></textarea>
      </div>
    </div>
    <div class="missing_word_after_answer" style="margin-top: 15px;">
      <b>Text to go after answers:</b>
      <div style="float: right; margin-right: 10%; font-size: 0.8em;">
        <a href="#" class="toggle_text_after_answers_link">HTML Editor</a>
        <a href="#" class="toggle_text_after_answers_link" style="display:none;">Rich Content Editor</a>
      </div>
      <div style="text-align: center;">
        <textarea style="width: 90%; height: 70px;" name="text_after_answers" class="text_after_answers"></textarea>
      </div>
    </div>
    <div class="question_comment question_correct_comment comment empty">
      <div class="comment_top"></div>
      <a href="#" class="comment_focus" title="Click to enter comments for a correct answer">
        <span class="ellipsis" aria-hidden="true">...</span>
        <i class="icon-edit standalone-icon"></i>
        <span class="screenreader-only">Click to enter comments for a correct answer</span>
      </a>
      <span id="correct_label" class="details">Correct answer comments</span>
      <input type="hidden" name="correct_comments_html" />
      <div class="correct_comments_html comment_html"></div>
    </div>
    <div class="question_comment question_incorrect_comment comment empty">
      <div class="comment_top"></div>
      <a href="#" class="comment_focus" title="Click to enter comments for a wrong answer">
        <span class="ellipsis" aria-hidden="true">...</span>
        <i class="icon-edit standalone-icon"></i>
        <span class="screenreader-only">Click to enter comments for a wrong answer</span>
      </a>
      <span id="wrong_label" class="details">Wrong answer comments</span>
      <input type="hidden" name="incorrect_comments_html" />
      <div class="incorrect_comments_html comment_html"></div>
    </div>
    <div class="question_comment question_neutral_comment comment empty">
      <div class="comment_top"></div>
      <a href="#" class="comment_focus" title="Click to enter general comments">
        <span class="ellipsis" aria-hidden="true">...</span>
        <i class="icon-edit standalone-icon"></i>
        <span class="screenreader-only">Click to enter general comments</span>
      </a>
      <span id="general_label" class="details">General answer comments</span>
      <input type="hidden" name="neutral_comments_html" />
      <div class="neutral_comments_html comment_html"></div>
    </div>
    <div class="clear"></div>
    <div class="button-container">
      <button type="button" class="btn btn-small cancel_link">Cancel</button>
      <button type="submit" class="btn btn-small submit_button btn-primary">Create/Update Question</button>
    </div>
  </div>
</div>
</form>
"##
        .replace("READONLY_MARK", if locks.points { "readonly" } else { "" })
        .replace("MAX_COMBINATIONS_MARK", max_combinations),
    );
}

pub(super) fn render_find_question_from_bank(out: &mut String, cid: i64, qid: i64) {
    let _ = write!(
        out,
        "<div id=\"find_question_dialog\" style=\"display: none;\">\n\
           <a href=\"/courses/{cid}/question_banks?include_bookmarked=1&amp;inherited=1\" class=\"find_question_banks_url\" style=\"display: none;\">&nbsp;</a>\n\
           <a href=\"/courses/{cid}/question_banks/{{{{ question_bank_id }}}}/questions?inherited=1\" class=\"question_bank_questions_url\" style=\"display: none;\">&nbsp;</a>\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/questions\" class=\"add_questions_url\" style=\"display: none;\">&nbsp;</a>\n\
           <div style=\"float: right; padding-right: 5px; line-height: 2.5em;\">\n\
             <a href=\"/courses/{cid}/question_banks\">View Course Question Banks</a>\n\
           </div>\n\
           <div class=\"clear\"></div>\n\
           <div class=\"message\" style=\"display: none;\"></div>\n\
           <table class=\"side_tabs_table\" style=\"width: 100%;\">\n\
             <tr>\n\
               <td class=\"left\">\n\
                 <ul class=\"side_tabs bank_list\">\n\
                   <li class=\"bank blank\" style=\"display: none;\">\n\
                     <a href=\"#\"><span class=\"title\">Bank Name</span><span class=\"id\" style=\"display: none;\">&nbsp;</span></a>\n\
                     <div class=\"sub_content\"><span class=\"cached_context_short_name\">&nbsp;</span>, <span class=\"assessment_question_count\">&nbsp;</span> questions</div>\n\
                   </li>\n\
                 </ul>\n\
               </td>\n\
               <td class=\"right\">\n\
                 <div class=\"side_tabs_content\">\n\
                   <div class=\"question_message\"></div>\n\
                   <div class=\"question_list_holder\" style=\"display: none;\">\n\
                     <a href=\"#\" class=\"select_all_link\">Select All</a> | <a href=\"#\" class=\"clear_all_link\">Clear All</a>\n\
                     <ul class=\"question_list unstyled_list\">\n\
                       <li class=\"found_question blank\" style=\"display: none;\">\n\
                         <input type=\"checkbox\"/>\n\
                         <label class=\"question_name\"></label>\n\
                         <div class=\"already_added_message\">this question is already on the quiz</div>\n\
                         <div class=\"question_text\"></div>\n\
                       </li>\n\
                     </ul>\n\
                     <a href=\"#\" class=\"page_link\">more questions</a>\n\
                     <div class=\"button-container quiz_group_select_holder\">\n\
                       <label for=\"quiz_group_select\">Add questions to the question group:</label>\n\
                       <select class=\"quiz_group_select\" id=\"quiz_group_select\">\n\
                         <option value=\"none\">[ No Group ]</option>\n\
                         <option class=\"bottom\" value=\"new\">[ Create Group ]</option>\n\
                       </select>\n\
                     </div>\n\
                     <div class=\"button-container\" style=\"margin-bottom: 5px;\">\n\
                       <button type=\"button\" class=\"btn submit_button\">Add Questions</button>\n\
                       <button type=\"button\" class=\"btn btn button-secondary cancel_button\">Cancel</button>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n\
               </td>\n\
             </tr>\n\
           </table>\n\
         </div>\n\
         <div id=\"find_bank_dialog\" style=\"display: none;\">\n\
           <a href=\"/courses/{cid}/question_banks?include_bookmarked=1&amp;inherited=1\" class=\"find_question_banks_url\" style=\"display: none;\">&nbsp;</a>\n\
           <div style=\"float: right; padding-right: 5px; line-height: 2.5em;\">\n\
             <a href=\"/courses/{cid}/question_banks\">View Course Question Banks</a>\n\
           </div>\n\
           <div class=\"clear\"></div>\n\
           <div class=\"message\" style=\"display: none;\"></div>\n\
           <div class=\"find_banks\">\n\
             Select a question bank from the list below to link it to the this quiz as a question group.\n\
             <ul class=\"side_tabs bank_list unstyled_list\">\n\
               <li class=\"bank blank\" style=\"display: none;\" tabIndex=\"0\" role=\"button\">\n\
                 <div class=\"title\">Bank Name</div>\n\
                 <span class=\"id\" style=\"display: none;\">&nbsp;</span>\n\
                 <div class=\"sub_content\"><span class=\"cached_context_short_name\">&nbsp;</span>, <span class=\"assessment_question_count\">&nbsp;</span> questions</div>\n\
               </li>\n\
             </ul>\n\
             <div class=\"button-container\" style=\"margin-bottom: 5px;\">\n\
               <button type=\"button\" class=\"btn submit_button\">Select Bank</button>\n\
               <button type=\"button\" class=\"btn btn button-secondary cancel_button\">Cancel</button>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div id=\"add_question_group_dialog\" style=\"display: none;\" title=\"Add a New Question Group\">\n\
           <h2>Add a New Question Group</h2>\n\
           <a href=\"/courses/{cid}/quizzes/{qid}/groups\" class=\"add_question_group_url\" style=\"display: none;\">&nbsp;</a>\n\
           <div>\n\
             <div class=\"form-control form-control--with-bottom-margin name\">\n\
               <label class=\"bold form-control__label\" for=\"found_question_group_name\">Group Name<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
               <div><input class=\"form-control__input form-control__input--without-margin\" id=\"found_question_group_name\" aria-describedby=\"question_group_name_message\" type=\"text\" required=\"true\" name=\"quiz_group[name]\" /></div>\n\
               <div class=\"form-control__message input-message__container hidden\"><i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i><span id=\"question_group_name_message\" class=\"input-message__text\"></span></div>\n\
             </div>\n\
             <div class=\"form-control form-control--with-bottom-margin pick\">\n\
               <label class=\"bold form-control__label\" for=\"found_question_group_pick\">Pick<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
               <div><input class=\"form-control__input form-control__input--without-margin\" required=\"true\" id=\"found_question_group_pick\" aria-describedby=\"question_group_pick_message\" type=\"text\" style=\"width: 50px; margin-bottom: 0px;\" name=\"quiz_group[pick_count]\" /> questions</div>\n\
               <div class=\"form-control__message input-message__container hidden\"><i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i><span id=\"question_group_pick_message\" class=\"input-message__text\"></span></div>\n\
             </div>\n\
             <div class=\"form-control points\">\n\
               <label class=\"bold form-control__label\" for=\"found_question_group_points\">Points per question<span aria-hidden=\"true\" class=\"asterisk\"> *</span></label>\n\
               <div><input class=\"form-control__input form-control__input--without-margin\" required=\"true\" id=\"found_question_group_points\" aria-describedby=\"question_group_points_message\" type=\"text\" style=\"width: 50px; margin-bottom: 0px;\" class=\"float_value\" name=\"quiz_group[question_points]\" /></div>\n\
               <div class=\"form-control__message input-message__container hidden\"><i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i><span id=\"question_group_points_message\" class=\"input-message__text\"></span></div>\n\
             </div>\n\
           </div>\n\
           <table class=\"formtable\"><tr><td colspan=\"2\"><div class=\"button-container\">\n\
             <button type=\"button\" class=\"btn submit_button\">Create Group</button>\n\
             <button type=\"button\" class=\"btn btn button-secondary cancel_button\">Cancel</button>\n\
           </div></td></tr></table>\n\
         </div>\n"
    );
}

fn render_move_question(out: &mut String) {
    out.push_str(
r##"<form id="move_quiz_item_form" style="display:none" class="form-dialog" title="Move Item">
  <div class="form-dialog-content">
    <h2 class="move-select-header">Where would you like to move <b class="quiz_item_name"></b>?</h2>
    <div class="child_container">
      <div class="move_select move_select_group">
        <div><label for="move_select_group">Into question group:</label></div>
        <select id="move_select_group"></select>
      </div>
      <div class="move_select move_select_question">
        <div><label for="move_select_question">Place:</label></div>
        <select id="move_select_question"></select>
      </div>
    </div>
  </div>
  <div class="form-controls">
    <button id="move_quiz_item_cancel_btn" class="cancel_button btn dialog_closer" type="button">Cancel</button>
    <button id="move_quiz_item_submit_btn" class="create_group btn btn-primary" data-text-while-loading='Saving...' type="submit">Save</button>
  </div>
</form>
"##,
    );
}

pub(super) fn render_equations_help(out: &mut String) {
    out.push_str(
r##"<div id="help_with_equations_dialog" style="display: none;">
  <div id="equations_dialog_tabs">
    <ul>
      <li><a href="#intro">Intro</a></li>
      <li><a href="#variables">Variables</a></li>
      <li><a href="#functions">Functions</a></li>
    </ul>
    <div id="intro">
      Calculated questions are based on a set of one or more formulas computed in order.  You can define intermediate variables in these formulas, but the numerical result of the last formula is what is used to generate the correct answer.  For example:
      <table>
        <tr><td><pre>7+3*5</pre></td><td><pre style="font-weight: bold;"> = 22</pre></td></tr>
        <tr><td><pre>value = 5*(6+7)</pre></td><td><pre style="font-weight: bold;"> = 65</pre></td></tr>
        <tr><td><pre>value + 6</pre></td><td><pre style="font-weight: bold;"> = 71</pre></td></tr>
      </table>
      For this set of formulas, the final answer is 71.  However, there are no predefined variables, so all students would have the same question with the same answer. See the &quot;variables&quot; tab for more information on variables.
    </div>
    <div id="variables">
      You can also define variables in your question text using brackets (&quot;What is [a] + [b]?&quot;).  For every variable, you&#39;ll see an &quot;Example Value&quot; based on the variable settings.  This allows you to check your math and make sure the formulas work.
      For example, if your question was &quot;What is [a] + 5?&quot; then you&#39;d be asked to define the variable &quot;a&quot;.  If the example value for &quot;a&quot; were 5.2, you could write:
      <table><tr><td><pre>a + 5</pre></td><td><pre style='font-weight: bold;'> = 10.2</pre></td></tr></table>
      With this formula you can generate any number of solution sets, with a different value of &quot;a&quot; in each set.  One student might see the question, &quot;What is 5.2 + 5?&quot; and another might see &quot;What is 9 + 5?&quot;.
    </div>
    <div id="functions">
      In addition to variables, there are also a collection of helper functions you can use to generate useful values.  For example:
      <table>
        <tr><td><pre>abs(-2)</pre></td><td><pre style="font-weight: bold;"> = 2</pre></td></tr>
        <tr><td><pre>ln(1)</pre></td><td><pre style="font-weight: bold;"> = 0</pre></td></tr>
        <tr><td><pre>round(5.253)</pre></td><td><pre style="font-weight: bold;"> = 5</pre></td></tr>
      </table>
      To see an explanation of a given helper function, select it from the list below:
      <p>
        <select id="calc_helper_methods"></select>
        <div id="calc_helper_method_description"></div>
        <div id="calc_helper_method_examples" style="margin: 5px 20px;"></div>
      </p>
    </div>
  </div>
</div>
"##,
    );
}

/// `form_tag`'s authenticity token input, or nothing without a token.
fn csrf_input(token: &str) -> String {
    if token.is_empty() {
        return String::new();
    }
    format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(token))
}
