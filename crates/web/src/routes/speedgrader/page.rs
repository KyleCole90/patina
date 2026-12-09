//! `GET /courses/{course_id}/gradebook/speed_grader`
//! (`GradebooksController#speed_grader` HTML + Accept-header JSON dispatch).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::page_env_store as penv;
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Datelike, NaiveDateTime, Timelike};
use minijinja::{Environment, Value as Tpl, context};
use serde_json::{Map, Value, json};

use super::common::{
    GradingRole, SgPerm, account_service_enabled, anonymize_students,
    can_view_other_grader_identities, course_allows_speed_grader, course_grants,
    filter_speed_grader_by_student_group, get_gradebook_settings,
    global_id, grade_as_group, grades_published, grading_role, is_quiz_lti, json_f64, opt_time,
    yaml_to_json,
};
use super::json::speed_grader_json_route;
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell, assets};

fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // Match Rails ERB::Util.html_escape: escape & < > " ' (as &#39;), never `/`
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                let s = value.to_string();
                let mut escaped = String::with_capacity(s.len());
                for ch in s.chars() {
                    match ch {
                        '&' => escaped.push_str("&amp;"),
                        '<' => escaped.push_str("&lt;"),
                        '>' => escaped.push_str("&gt;"),
                        '"' => escaped.push_str("&quot;"),
                        '\'' => escaped.push_str("&#39;"),
                        _ => escaped.push(ch),
                    }
                }
                out.write_str(&escaped)?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_template(
            "speed_grader.html",
            include_str!("../../../templates/speedgrader/speed_grader.html"),
        )
        .expect("speed_grader template");
        e.add_template(
            "rubric_full.html",
            include_str!("../../../templates/speedgrader/rubric_full.html"),
        )
        .expect("rubric_full template");
        e.add_template(
            "rubric_summary.html",
            include_str!("../../../templates/speedgrader/rubric_summary.html"),
        )
        .expect("rubric_summary template");
        e.add_template(
            "rubric_dialog.html",
            include_str!("../../../templates/speedgrader/rubric_dialog.html"),
        )
        .expect("rubric_dialog template");
        e
    })
}

pub async fn speed_grader_route(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    // Dispatch JSON Accept headers to the JSON handler (Rails respond_to format.json).
    let accept = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("*/*");
    if accept.contains("application/json")
        && !accept.contains("text/html")
        && !accept.starts_with("*/*")
    {
        return speed_grader_json_route(State(app), Path(course_id), req).await;
    }

    let eg_sort_by = extract_cookie(
        req.headers()
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        "eg_sort_by",
    );

    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| speed_grader_page_action(r, course_id, eg_sort_by, headers))
    .await
}

fn extract_cookie(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

async fn speed_grader_page_action(
    req: Req,
    course_raw: String,
    eg_sort_by: Option<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = match crate::routes::courses::page_course_id(&req, &course_raw, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };

    let shell = Shell::load(&req).await?;
    let course_shell = CourseShell::load(
        &req,
        &shell,
        cid,
        &[
            "manage_grades",
            "view_all_grades",
            "read_as_admin",
            "view_audit_trail",
            "manage_rubrics",
        ],
    )
    .await?;

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return Err(Fallback::NOT_FOUND);
    };

    let account_chain = penv::account_chain_settings(pool, course.account_id).await?;
    if !course_allows_speed_grader(&course, &account_chain) {
        let loc = format!("{}/courses/{}/gradebook", shell.base_url, course.id);
        let msg = "SpeedGrader is disabled for this course";
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &loc, "notice", msg, true);
    }
    let at = crate::page::error_pages::ErrorAt::new("Course", course.id, Some("grades"));

    let manage_grades = course_shell.can("manage_grades");
    let view_all_grades = course_shell.can("view_all_grades");
    if !manage_grades && !view_all_grades {
        return Err(Fallback::unauthorized_at(at));
    }

    if shell.flag(Owner::Root, "rce_lite_enabled_speedgrader_comments") {
        return Err(Fallback("rce_lite_enabled_speedgrader_comments"));
    }

    // a blank `assignment_id` leaves `@assignment` nil: `@assignment.moderated_grading?` raises
    let raw_aid = req.params.get("assignment_id").filter(|v| !v.trim().is_empty());
    let Some(raw_aid) = raw_aid else {
        return Err(Fallback::nil_method("moderated_grading?"));
    };
    // `.find(params[:assignment_id])` casts the param like `String#to_i`
    let aid = crate::api::paginate::ruby_to_i(raw_aid);
    let Some(assignment) = db::assignment_in_course(pool, course.id, aid, true).await? else {
        return Err(Fallback::not_found_at(at));
    };

    // Policy & flags via SgPerm (reusing the same policy/flag model as JSON & APIs)
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![
            AccountId(course.account_id),
            AccountId(course.root_account_id),
            AccountId(shell.root.id),
        ],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load_from_ctx(&req.ctx, &scope).await?;

    let platform_sg_flag = perm
        .course_flag(course.id, "platform_service_speedgrader")
        .await?;
    if platform_sg_flag {
        return Err(Fallback("platform_service_speedgrader enabled"));
    }
    // peer review sub assignments are only supported in the platform service speedgrader
    if assignment.r#type.as_deref() == Some("PeerReviewSubAssignment") {
        return Err(Fallback::not_found_at(at));
    }

    if assignment.workflow_state == "unpublished" {
        // `polymorphic_url([@context, @assignment])` names a route per class
        if assignment.r#type.as_deref().is_some_and(|t| t != "Assignment") {
            return Err(Fallback("speed_grader unpublished assignment"));
        }
        super::common::ensure_moderation_grader(pool, &assignment, me, req.ctx.clock.now_naive()).await?;
        let loc = format!("{}/courses/{}/assignments/{}", shell.base_url, course.id, assignment.id);
        let msg = "SpeedGrader is enabled only for published content.";
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &loc, "notice", msg, true);
    }

    // Check unported / rare cases with named fallback reasons
    if db::has_non_migrated_plagiarism_tool(pool, assignment.id).await? {
        return Err(Fallback("speed_grader plagiarism tool"));
    }
    let filter_sg_flag = perm
        .account_flag(course.root_account_id, "filter_speed_grader_by_student_group")
        .await?;
    if filter_speed_grader_by_student_group(&course, filter_sg_flag) {
        return Err(Fallback("speed_grader student_group_filter"));
    }
    // `differentiated_assignments_applies?`: no base date, only the overrides'
    let only_overrides = assignment.only_visible_to_overrides.unwrap_or(false);
    // `translated_due_date_for_speedgrader`: `multiple_due_dates_apply_to?(@current_user)`
    let overrides = db::override_due_dates_for_assignment(pool, assignment.id).await?;
    let multiple_due_dates = if overrides.is_empty() {
        false
    } else {
        if overrides
            .iter()
            .any(|o| o.module_override || o.unassign_item || matches!(o.set_type.as_str(), "ADHOC" | "Noop"))
        {
            return Err(Fallback("speed_grader assignment overrides"));
        }
        let enrollments = db::viewer_enrollment_types(pool, course.id, me).await?;
        let is = |types: &[&str]| enrollments.iter().any(|(t, _)| types.contains(&t.as_str()));
        if is(&["StudentEnrollment", "StudentViewEnrollment", "ObserverEnrollment"])
            || enrollments.iter().any(|(_, limited)| *limited)
            || !(enrollments.is_empty() || is(&["TeacherEnrollment", "TaEnrollment", "DesignerEnrollment"]))
        {
            return Err(Fallback("speed_grader assignment overrides"));
        }
        if enrollments.is_empty() {
            // `all_due_dates.length > 1`: the overrides plus the base date unless differentiated
            overrides.len() + usize::from(!only_overrides) > 1
        } else {
            // admin: `all_dates_visible_to(user).map { due_at.to_i / 60 }.uniq.size > 1`
            let minute = |d: Option<NaiveDateTime>| d.map(|d| d.and_utc().timestamp().div_euclid(60));
            let mut seen: HashSet<Option<i64>> = overrides.iter().map(|o| minute(o.due_at)).collect();
            if !only_overrides {
                seen.insert(minute(assignment.due_at));
            }
            seen.len() > 1
        }
    };
    if perm.account_flag(shell.root.id, "kaltura").await? {
        return Err(Fallback("speed_grader kaltura feature"));
    }

    // Side effect: ensure current user has a moderation_grader row on moderated assignments
    let now = req.ctx.clock.now_naive();
    let mut mod_graders = super::common::ensure_moderation_grader(pool, &assignment, me, now).await?;

    let enhanced_rubrics_enabled = perm.course_flag(course.id, "enhanced_rubrics").await?;
    let rubric_assoc = db::active_rubric_association_for_assignment(pool, assignment.id).await?;
    let rubric = match rubric_assoc.as_ref() {
        Some(assoc) => db::find_rubric(pool, assoc.rubric_id).await?,
        None => None,
    };
    let rubric_outcome_data: Value = if enhanced_rubrics_enabled {
        match rubric.as_ref() {
            Some(r) => {
                let ids = extract_rubric_outcome_ids(r.data.as_deref());
                if ids.is_empty() {
                    json!([])
                } else {
                    let outcomes = db::learning_outcomes_by_ids(pool, &ids).await?;
                    Value::Array(
                        outcomes
                            .into_iter()
                            .map(|o| json!({ "id": o.id, "display_name": o.display_name }))
                            .collect(),
                    )
                }
            }
            None => Value::Null,
        }
    } else {
        json!([])
    };

    let non_scoring_rubrics = shell.flag(Owner::Root, "non_scoring_rubrics");
    if non_scoring_rubrics {
        let acct_scales = shell.flag(Owner::Root, "account_level_mastery_scales");
        if acct_scales || db::has_active_outcome_proficiency(pool, course.id, course.account_id).await? {
            return Err(Fallback("speed_grader outcome_proficiency"));
        }
    }

    let quiz = db::quiz_for_assignment(pool, assignment.id).await?;
    let anon_survey = quiz.as_ref().is_some_and(|q| {
        q.quiz_type.as_deref() == Some("survey") && q.anonymous_submissions.unwrap_or(false)
    });
    let anon_students = anonymize_students(pool, &assignment).await?;
    let force_anon_grading = anon_survey || anon_students;
    let force_anon_reason = if anon_survey {
        "Student names must be hidden because this is an anonymous survey."
    } else if anon_students {
        "Student names must be hidden because anonymous grading is required."
    } else {
        ""
    };

    let (
        role,
        can_view_other_graders,
        can_view_audit_trail,
        can_delete_attachments,
        can_reassign,
        can_grade_assignment,
        user_enrollment_completed,
    ) = perm
        .ask(|p| {
            let role = grading_role(p, &assignment, me);
            let other_graders = can_view_other_grader_identities(p, &assignment, me);
            let auditable = assignment.anonymous_grading || assignment.moderated_grading;
            let muted = assignment.muted.unwrap_or(false);
            let audit = auditable
                && !muted
                && grades_published(&assignment)
                && course_grants(p, course.id, me, "view_audit_trail");
            let become_user = p
                .facts
                .accounts
                .get(&AccountId(shell.root.id))
                .is_some_and(|acc| p.grants(acc, Some(UserId(me)), "become_user"));
            let reassign = (assignment.final_grader_id.is_none()
                || assignment.final_grader_id == Some(me))
                && manage_grades;
            let can_grade = manage_grades;
            // `@context_enrollment.try(:completed?)`
            let enr_completed = p
                .facts
                .enrollments
                .iter()
                .find(|e| e.user == UserId(me) && e.course == CourseId(course.id))
                .is_some_and(|e| e.workflow_state == "completed");
            (
                role,
                other_graders,
                audit,
                become_user,
                reassign,
                can_grade,
                enr_completed,
            )
        })
        .await?;

    let course_completed = course.workflow_state == "completed";
    let can_comment_on_submission = !course_completed && !user_enrollment_completed;

    // Flags for ENV and template
    let single_nq_session = perm
        .site_admin_flag("single_new_quiz_session_in_speedgrader")
        .await?;
    let nq_gbq = perm
        .site_admin_flag("new_quizzes_grade_by_question_in_speedgrader")
        .await?;
    let emojis_enabled = perm.course_flag(course.id, "submission_comment_emojis").await?;
    let custom_statuses_enabled = perm.site_admin_flag("custom_gradebook_statuses").await?;
    let outcome_extra_credit = perm.course_flag(course.id, "outcome_extra_credit").await?;
    let a2_flag = perm.course_flag(course.id, "assignments_2_student").await?;
    let is_discussion = assignment.submission_types.as_deref() == Some("discussion_topic");
    let is_wiki = assignment.submission_types.as_deref() == Some("wiki_page");
    let a2_enabled = a2_flag && quiz.is_none() && !is_discussion && !is_wiki && !is_quiz_lti(&assignment);
    let stickers_flag = perm.course_flag(course.id, "submission_stickers").await?;
    let stickers_enabled = stickers_flag
        && a2_enabled
        && !matches!(role, GradingRole::Moderator | GradingRole::ProvisionalGrader);
    let assignment_missing_shortcut = perm.site_admin_flag("assignment_missing_shortcut").await?;
    let multiselect_filters_enabled = perm
        .site_admin_flag("multiselect_gradebook_filters")
        .await?;
    let new_gb_plagiarism = perm
        .account_flag(course.root_account_id, "new_gradebook_plagiarism_indicator")
        .await?;
    let comment_library_enabled = perm
        .account_flag(course.root_account_id, "assignment_comment_library")
        .await?;
    let studio_media_capture = shell.flag(Owner::SiteAdmin, "speedgrader_studio_media_capture");
    let discussion_checkpoints = shell.flag(Owner::SiteAdmin, "discussion_checkpoints")
        || perm.course_flag(course.id, "discussion_checkpoints").await?;
    // `Assignment#checkpoints_parent?`: `course.account.discussion_checkpoints_enabled?`
    let checkpoints_parent = assignment.has_sub_assignments.unwrap_or(false)
        && perm.account_flag(course.account_id, "discussion_checkpoints").await?;
    let avatars_enabled = account_service_enabled(pool, course.account_id, "avatars").await?;

    // User preferences & gradebook settings
    let user_rows = db::users_by_ids(pool, &[me]).await?;
    let user_prefs_raw = user_rows.first().and_then(|u| u.preferences.as_deref());
    let grade_by_question = user_prefs_raw
        .and_then(|raw| yaml::decode(raw).ok())
        .and_then(|y| match y {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
                entries.into_iter().find_map(|(k, v)| match k {
                    Yaml::Symbol(s) | Yaml::Str(s)
                        if s == "enable_speedgrader_grade_by_question" =>
                    {
                        Some(match v {
                            Yaml::Bool(b) => b,
                            Yaml::Str(s) => s == "true" || s == "1",
                            Yaml::Int(n) => n != 0,
                            _ => false,
                        })
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap_or(false);

    let course_gid = global_id(pool, course.id).await?;
    let gb_settings = get_gradebook_settings(pool, me, user_prefs_raw, course_gid).await?;
    let selected_section_id = gb_settings
        .get("filter_rows_by")
        .and_then(|v| v.get("section_id"))
        .cloned()
        .unwrap_or(Value::Null);
    let selected_section_ids = gb_settings
        .get("filter_rows_by")
        .and_then(|v| v.get("section_ids"))
        .cloned()
        .unwrap_or(Value::Null);

    // Emoji deny list from root account settings
    let emoji_deny_list = shell
        .root
        .settings
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|y| match y {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
                entries.into_iter().find_map(|(k, v)| match k {
                    Yaml::Symbol(s) | Yaml::Str(s) if s == "emoji_deny_list" => {
                        Some(yaml_to_json(&v))
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap_or(Value::Null);

    // Anonymous grader identities (`ordered_moderation_graders_with_slot_taken`)
    // DB query already orders by PostgreSQL collation `ORDER BY anonymous_id ASC`.
    let mut anonymous_identities = Map::new();
    if assignment.moderated_grading {
        let taken: Vec<&db::ModerationGraderRow> =
            mod_graders.iter().filter(|mg| mg.slot_taken).collect();
        for (idx, mg) in taken.iter().enumerate() {
            let mut m = Map::new();
            m.insert("name".into(), json!(format!("Grader {}", idx + 1)));
            m.insert("id".into(), json!(mg.anonymous_id));
            anonymous_identities.insert(mg.anonymous_id.clone(), Value::Object(m));
        }
    }

    // Instructor selectable states (`instructor_selectable_states_by_provisional_grade_id`)
    let mut instructor_selectable_states = Map::new();
    if assignment.moderated_grading {
        let active_instructors: HashSet<i64> =
            db::active_instructor_user_ids(pool, course.id)
                .await?
                .into_iter()
                .collect();
        let all_pgs = db::provisional_grades_for_assignment(pool, assignment.id).await?;
        for pg in &all_pgs {
            instructor_selectable_states.insert(
                pg.id.to_string(),
                json!(active_instructors.contains(&pg.scorer_id)),
            );
        }
    }

    // Custom grade statuses
    let custom_grade_statuses: Vec<Value> = if custom_statuses_enabled {
        db::active_custom_grade_statuses(pool, course.root_account_id)
            .await?
            .into_iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "color": s.color,
                    "name": s.name,
                    "workflow_state": s.workflow_state,
                    "root_account_id": s.root_account_id,
                    "created_by_id": s.created_by_id,
                    "deleted_by_id": s.deleted_by_id,
                    "created_at": opt_time(s.created_at),
                    "updated_at": opt_time(s.updated_at),
                    "applies_to_submissions": s.applies_to_submissions,
                    "applies_to_final_grade": s.applies_to_final_grade,
                    "allow_final_grade_value": s.allow_final_grade_value,
                    "icon": s.icon,
                })
            })
            .collect()
    } else {
        vec![]
    };

    // Late policy
    let parse_dec = |s: Option<&str>| -> Value {
        s.and_then(|x| x.parse::<f64>().ok())
            .map_or(Value::Null, json_f64)
    };
    let late_policy_json = db::course_late_policy(pool, course.id)
        .await?
        .map(|lp| {
            json!({
                "id": lp.id,
                "course_id": lp.course_id,
                "missing_submission_deduction_enabled": lp.missing_submission_deduction_enabled,
                "missing_submission_deduction": parse_dec(lp.missing_submission_deduction.as_deref()),
                "late_submission_deduction_enabled": lp.late_submission_deduction_enabled,
                "late_submission_deduction": parse_dec(lp.late_submission_deduction.as_deref()),
                "late_submission_interval": lp.late_submission_interval,
                "late_submission_minimum_percent_enabled": lp.late_submission_minimum_percent_enabled,
                "late_submission_minimum_percent": parse_dec(lp.late_submission_minimum_percent.as_deref()),
                "created_at": lp.created_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "updated_at": lp.updated_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "root_account_id": course.root_account_id,
            })
        })
        .unwrap_or(Value::Null);

    // Rubric JSON (style: "full")
    let rubric_json_val = match rubric.as_ref() {
        Some(r) => build_rubric_full_json(r),
        None => Value::Null,
    };

    let read_as_admin = course_shell.can("read_as_admin");
    let assignment_title = assignment.title.clone().unwrap_or_default();
    let grading_type = assignment
        .grading_type
        .clone()
        .unwrap_or_else(|| "points".into());
    let lti_retrieve_url = format!(
        "{}/courses/{}/external_tools/retrieve?assignment_id={}&display=borderless&new_quizzes_native_experience_sessionless=false",
        shell.base_url, course.id, assignment.id
    );

    // Build ENV in the exact order Rails emits it
    let mut env = Map::new();
    env.insert("PLATFORM_SERVICE_SPEEDGRADER_ENABLED".into(), json!(false));
    env.insert("SINGLE_NQ_SESSION_ENABLED".into(), json!(single_nq_session));
    env.insert("NQ_GRADE_BY_QUESTION_ENABLED".into(), json!(nq_gbq));
    env.insert("GRADE_BY_QUESTION".into(), json!(grade_by_question));
    env.insert("EMOJIS_ENABLED".into(), json!(emojis_enabled));
    env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list);
    env.insert("MANAGE_GRADES".into(), json!(manage_grades));
    env.insert("READ_AS_ADMIN".into(), json!(read_as_admin));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("speed_grader"));
    env.insert("can_view_audit_trail".into(), json!(can_view_audit_trail));
    env.insert("context_url".into(), json!(format!("/courses/{}/grades", course.id)));
    env.insert(
        "settings_url".into(),
        json!(format!("/courses/{}/gradebook/speed_grader_settings", course.id)),
    );
    env.insert("force_anonymous_grading".into(), json!(force_anon_grading));
    env.insert("anonymous_identities".into(), Value::Object(anonymous_identities));
    env.insert(
        "instructor_selectable_states".into(),
        Value::Object(instructor_selectable_states),
    );
    env.insert("final_grader_id".into(), json!(assignment.final_grader_id));
    env.insert("grading_role".into(), json!(role.as_str()));
    env.insert("grading_type".into(), json!(grading_type));
    env.insert("lti_retrieve_url".into(), json!(lti_retrieve_url));
    env.insert("course_id".into(), json!(course.id));
    env.insert("assignment_id".into(), json!(assignment.id));
    env.insert("custom_grade_statuses".into(), Value::Array(custom_grade_statuses));
    env.insert("assignment_title".into(), json!(assignment_title));
    env.insert("rubric".into(), rubric_json_val);
    env.insert("nonScoringRubrics".into(), json!(non_scoring_rubrics));
    env.insert("outcome_extra_credit_enabled".into(), json!(outcome_extra_credit));
    env.insert("outcome_proficiency".into(), Value::Null);
    env.insert("group_comments_per_attempt".into(), json!(a2_enabled));
    env.insert("can_comment_on_submission".into(), json!(can_comment_on_submission));
    env.insert("show_help_menu_item".into(), json!(true));
    env.insert(
        "help_url".into(),
        json!("https://community.canvaslms.com/t5/Instructor-Guide/tkb-p/Instructor#SpeedGrader"),
    );
    env.insert(
        "update_submission_grade_url".into(),
        json!(format!("/courses/{}/gradebook/update_submission", course.id)),
    );
    env.insert("can_delete_attachments".into(), json!(can_delete_attachments));
    env.insert("media_comment_asset_string".into(), json!(format!("user_{me}")));
    env.insert("late_policy".into(), late_policy_json);
    env.insert("assignment_missing_shortcut".into(), json!(assignment_missing_shortcut));
    env.insert("enhanced_rubrics_enabled".into(), json!(enhanced_rubrics_enabled));
    env.insert("rubric_outcome_data".into(), rubric_outcome_data);
    env.insert("multiselect_filters_enabled".into(), json!(multiselect_filters_enabled));

    if role == GradingRole::Moderator {
        env.insert(
            "provisional_select_url".into(),
            json!(format!(
                "/api/v1/courses/{}/assignments/{}/provisional_grades/%7B%7Bprovisional_grade_id%7D%7D/select",
                course.id, assignment.id
            )),
        );
    }
    if !(grades_published(&assignment) || can_view_other_graders) {
        if let Some(mg) = mod_graders.iter().find(|mg| mg.user_id == me) {
            env.insert("current_anonymous_id".into(), json!(mg.anonymous_id));
        }
    }
    env.insert("selected_section_id".into(), selected_section_id);
    env.insert("selected_section_ids".into(), selected_section_ids);
    if new_gb_plagiarism {
        env.insert("new_gradebook_plagiarism_icons_enabled".into(), json!(true));
    }
    if let Some(q) = quiz.as_ref() {
        env.insert(
            "quiz_history_url".into(),
            json!(format!(
                "/courses/{}/quizzes/{}/history?user_id=%7B%7Buser_id%7D%7D",
                course.id, q.id
            )),
        );
    }
    env.insert(
        "filter_speed_grader_by_student_group_feature_enabled".into(),
        json!(filter_sg_flag),
    );
    env.insert(
        "assignment_comment_library_feature_enabled".into(),
        json!(comment_library_enabled),
    );

    let update_rubric_assessment_url = rubric_assoc.as_ref().map(|assoc| {
        format!(
            "/courses/{}/rubric_associations/{}/assessments",
            course.id, assoc.id
        )
    });
    if let Some(ref url) = update_rubric_assessment_url {
        env.insert("update_rubric_assessment_url".into(), json!(url));
    }

    // View-level js_env keys (speed_grader.html.erb:22-29)
    env.insert(
        "RUBRIC_ASSESSMENT".into(),
        json!({
            "assessor_id": me.to_string(),
            "assessment_type": if can_grade_assignment { "grading" } else { "peer_review" },
        }),
    );
    env.insert("studio_media_capture_enabled".into(), json!(studio_media_capture));
    let entry_id = req.params.get("entry_id").map(|s| Value::String(s.to_string())).unwrap_or(Value::Null);
    env.insert("ENTRY_ID".into(), entry_id);

    // Render rubric partials if active rubric association exists
    let (rubric_full_html, rubric_summary_html, rubric_dialog_html) =
        if let (Some(assoc), Some(r)) = (rubric_assoc.as_ref(), rubric.as_ref()) {
            let assets_ref = assets::get().map_err(Fallback)?;
            let find_png = assets_ref
                .url_for("images/find.png")
                .ok_or(Fallback("find.png asset"))?;
            let rubric_comment_png = assets_ref
                .url_for("images/rubric_comment.png")
                .ok_or(Fallback("rubric_comment.png asset"))?;
            let assessments_count =
                db::rubric_assessments_count_for_association(pool, assoc.id).await?;
            let range_rating_enabled = shell.flag(Owner::Root, "rubric_criterion_range");
            let can_manage_rubrics = course_shell.can("manage_rubrics");
            let show_grading_checkbox = !matches!(
                assignment.submission_types.as_deref(),
                Some("online_quiz") | Some("not_graded")
            );
            let full = render_rubric_full(
                &course,
                assoc,
                r,
                &shell.base_url,
                &find_png,
                &rubric_comment_png,
                manage_grades,
                can_manage_rubrics,
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox,
                assessments_count,
            )?;
            let summary = render_rubric_summary(r, checkpoints_parent)?;
            let dialog = templates()
                .get_template("rubric_dialog.html")
                .and_then(|t| t.render(context! {}))
                .map_err(|e| Fallback::template_error("rubric_dialog", &e))?;
            (full, summary, dialog)
        } else {
            (String::new(), String::new(), String::new())
        };

    // URLs for file previews/downloads (respecting anonymize_students!)
    let (preview_url, download_url, comment_attachment_url) = if anon_students {
        (
            format!(
                "/courses/{}/assignments/{}/anonymous_submissions/%7B%7BanonymousId%7D%7D?download=%7B%7BattachmentId%7D%7D&inline=1",
                course.id, assignment.id
            ),
            format!(
                "/courses/{}/assignments/{}/anonymous_submissions/%7B%7BanonymousId%7D%7D?download=%7B%7BattachmentId%7D%7D",
                course.id, assignment.id
            ),
            format!(
                "/courses/{}/assignments/{}/anonymous_submissions/%7B%7B%20submitter_id%20%7D%7D?comment_id=%7B%7B+comment_id+%7D%7D&download=%7B%7B+id+%7D%7D",
                course.id, assignment.id
            ),
        )
    } else {
        (
            format!(
                "/courses/{}/assignments/{}/submissions/%7B%7BsubmissionId%7D%7D?download=%7B%7BattachmentId%7D%7D&inline=1",
                course.id, assignment.id
            ),
            format!(
                "/courses/{}/assignments/{}/submissions/%7B%7BsubmissionId%7D%7D?download=%7B%7BattachmentId%7D%7D",
                course.id, assignment.id
            ),
            format!(
                "/courses/{}/assignments/{}/submissions/%7B%7B%20submitter_id%20%7D%7D?comment_id=%7B%7B+comment_id+%7D%7D&download=%7B%7B+id+%7D%7D",
                course.id, assignment.id
            ),
        )
    };

    // `datetime_string` in `Time.zone`
    let zone = shell.zone()?;
    let due_date_text = if multiple_due_dates {
        "Due: Multiple Due Dates".to_string()
    } else if assignment.due_at.is_none() && only_overrides {
        // `active_assignment_overrides.where(due_at_overridden: true).pluck(:due_at).uniq`
        let dates: BTreeSet<Option<NaiveDateTime>> =
            db::active_overrides_for_assignment(pool, assignment.id).await?.into_iter().filter(|o| o.due_at_overridden).map(|o| o.due_at).collect();
        if assignment.has_sub_assignments.unwrap_or(false) || dates.contains(&None) || dates.len() > 1 {
            return Err(Fallback("speed_grader assignment overrides"));
        }
        format_speedgrader_due_date(dates.into_iter().next().flatten().map(|d| zone.utc_to_local(d)), zone.utc_to_local(now))
    } else {
        format_speedgrader_due_date(assignment.due_at.map(|d| zone.utc_to_local(d)), zone.utc_to_local(now))
    };
    let course_short_name = course
        .course_code
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(course.name.as_deref())
        .unwrap_or("")
        .to_string();
    let course_name = course.name.clone().unwrap_or_default();
    let has_active_rubric = rubric_assoc.is_some() && rubric.is_some();
    let show_grade_container = manage_grades || (course_completed && read_as_admin);
    let show_grading_section =
        has_active_rubric || can_view_audit_trail || show_grade_container;
    // `I18n.n(round_if_whole(nil))` renders nothing
    let points_possible_rounded = assignment.points_possible.map_or(String::new(), format_round_if_whole);
    let supports_gbq = quiz.is_some() || is_quiz_lti(&assignment);

    let content = templates()
        .get_template("speed_grader.html")
        .and_then(|t| {
            t.render(context! {
                course_id => course.id,
                assignment_id => assignment.id,
                base_url => shell.base_url.as_str(),
                assignment_title => assignment_title.as_str(),
                due_date_text => due_date_text.as_str(),
                course_short_name => course_short_name.as_str(),
                avatars_enabled,
                grade_as_group => grade_as_group(&assignment),
                preview_url => preview_url.as_str(),
                download_url => download_url.as_str(),
                comment_attachment_url => comment_attachment_url.as_str(),
                show_discussions_nav => discussion_checkpoints && is_discussion,
                has_active_rubric,
                manage_grades,
                rubric_full_html => Tpl::from_safe_string(rubric_full_html),
                rubric_dialog_html => Tpl::from_safe_string(rubric_dialog_html),
                rubric_summary_html => Tpl::from_safe_string(rubric_summary_html),
                update_rubric_assessment_url => update_rubric_assessment_url.as_deref().unwrap_or(""),
                show_grading_section,
                show_grade_container,
                has_sub_assignments => assignment.has_sub_assignments.unwrap_or(false),
                checkpoints_parent,
                grading_type => grading_type.as_str(),
                points_possible_rounded => points_possible_rounded.as_str(),
                stickers_enabled,
                a2_enabled,
                can_comment_on_submission,
                has_group_category => assignment.group_category_id.is_some(),
                studio_media_capture_enabled => studio_media_capture,
                emojis_enabled,
                can_reassign_submissions => can_reassign,
                anonymize_students => anon_students,
                eg_sort_by => eg_sort_by.as_deref().unwrap_or(""),
                anonymous_grading => assignment.anonymous_grading,
                force_anonymous_grading => force_anon_grading,
                force_anonymous_grading_reason => force_anon_reason,
                supports_grade_by_question => supports_gbq,
                grade_by_question,
                discussion_checkpoints_enabled => discussion_checkpoints,
            })
        })
        .map_err(|e| Fallback::template_error("speed_grader", &e))?;

    let mut page = course_shell.page(Page {
        title: Some(format!("{assignment_title}, SpeedGrader, {course_name}")),
        js_bundles: vec!["speed_grader"],
        css_bundles: vec!["speed_grader"],
        env,
        body_classes: vec!["ic-no-flex-layout", "full-width"],
        keyboard_navigation: (!shell.flag(Owner::User, "disable_keyboard_shortcuts"))
            .then(|| r#"<ul class="navigation_list" tabindex="-1"></ul>"#.to_string()),
        crumbs: vec![Crumb::link("Grades", format!("/courses/{}/grades", course.id))],
        active_tab: Some("grades".into()),
        context_in_env: true,
        content,
        no_headers: true,
        outer_frame: true,
        remotes: Some(json!({
            "ams": {
                "launch_url": Value::Null,
                "api_url": Value::Null,
            }
        })),
        ..Default::default()
    });
    // `@show_left_side = false`
    page.tabs = None;

    let res = page::render(&req, &shell, page).await?;
    // `log_asset_access(["speed_grader", @context], "grades", "other")`
    let membership = canvas_db::assignments_store::context_enrollment_type(pool, course.id, me)
        .await
        .map_err(Fallback::after_write)?;
    canvas_db::courses_rows::log_course_asset_access(
        pool,
        me,
        course.id,
        course.root_account_id,
        &format!("speed_grader:course_{}", course.id),
        "grades",
        "other",
        membership.as_deref(),
        None,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(res)
}

fn format_speedgrader_due_date(due_at: Option<NaiveDateTime>, now: NaiveDateTime) -> String {
    let Some(dt) = due_at else {
        return "Due: No Due Date".to_string();
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS[(dt.month().saturating_sub(1)) as usize];
    let day = dt.day();
    let (is_pm, hour12) = dt.hour12();
    let ampm = if is_pm { "pm" } else { "am" };
    let min = dt.minute();
    if dt.year() == now.year() {
        format!("Due: {mon} {day} at {hour12}:{min:02}{ampm}")
    } else {
        format!("Due: {mon} {day}, {} at {hour12}:{min:02}{ampm}", dt.year())
    }
}

fn format_round_if_whole(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

fn format_float_one_dec(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{:.1}", v)
    } else {
        format!("{v}")
    }
}

fn truncate_text(s: &str, max_len: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_len {
        s.to_string()
    } else if max_len <= 3 {
        chars[..max_len].iter().collect()
    } else {
        let mut out: String = chars[..max_len - 3].iter().collect();
        out.push_str("...");
        out
    }
}

pub(crate) fn build_rubric_full_json(r: &db::SgRubric) -> Value {
    let data = r
        .data
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let mut obj = Map::new();
    obj.insert("id".into(), json!(r.id));
    obj.insert("title".into(), json!(r.title));
    obj.insert("context_id".into(), json!(r.context_id));
    obj.insert("context_type".into(), json!(r.context_type));
    obj.insert(
        "points_possible".into(),
        r.points_possible.map_or(Value::Null, json_f64),
    );
    obj.insert("reusable".into(), json!(r.reusable.unwrap_or(false)));
    obj.insert("public".into(), json!(false));
    obj.insert("read_only".into(), json!(r.read_only.unwrap_or(false)));
    obj.insert(
        "free_form_criterion_comments".into(),
        json!(r.free_form_criterion_comments),
    );
    obj.insert("hide_score_total".into(), json!(r.hide_score_total));
    obj.insert("data".into(), data.clone());
    obj.insert("rating_order".into(), json!("descending"));
    obj.insert("button_display".into(), json!("numeric"));
    obj.insert("criteria".into(), data);
    Value::Object(obj)
}

#[derive(Clone)]
struct ParsedRating {
    id: String,
    description: String,
    long_description: String,
    points: f64,
    points_is_int: bool,
}

#[derive(Clone)]
struct ParsedCriterion {
    id: String,
    description: String,
    long_description: String,
    points: f64,
    points_is_int: bool,
    mastery_points: Option<f64>,
    learning_outcome_id: Option<i64>,
    ignore_for_scoring: bool,
    criterion_use_range: bool,
    ratings: Vec<ParsedRating>,
}

fn parse_rubric_criteria_for_view(raw: Option<&str>) -> Vec<ParsedCriterion> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(Yaml::Array(items)) = yaml::decode(s) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|item| {
            let entries = match item {
                Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
                _ => return None,
            };
            let get = |name: &str| -> Option<&Yaml> {
                entries.iter().find_map(|(k, v)| match k {
                    Yaml::Str(s) | Yaml::Symbol(s) if s == name => Some(v),
                    _ => None,
                })
            };
            let as_str = |v: &Yaml| match v {
                Yaml::Str(s) => s.clone(),
                Yaml::Int(n) => n.to_string(),
                _ => String::new(),
            };
            let as_f64 = |v: &Yaml| match v {
                Yaml::Float(f) => Some(*f),
                Yaml::Int(n) => Some(*n as f64),
                Yaml::Str(s) => s.parse::<f64>().ok(),
                _ => None,
            };
            let id = get("id").map(as_str).unwrap_or_default();
            let description = get("description")
                .map(as_str)
                .unwrap_or_else(|| "Description of criterion".into());
            let long_description = get("long_description").map(as_str).unwrap_or_default();
            let raw_c_pts = get("points");
            let points = raw_c_pts.and_then(as_f64).unwrap_or(0.0);
            let points_is_int = matches!(raw_c_pts, Some(Yaml::Int(_)));
            let mastery_points = get("mastery_points").and_then(as_f64);
            let learning_outcome_id = get("learning_outcome_id").and_then(|v| match v {
                Yaml::Int(n) => Some(*n),
                Yaml::Str(s) => s.parse::<i64>().ok(),
                _ => None,
            });
            let ignore_for_scoring = matches!(get("ignore_for_scoring"), Some(Yaml::Bool(true)));
            let criterion_use_range = matches!(get("criterion_use_range"), Some(Yaml::Bool(true)));
            let ratings = match get("ratings") {
                Some(Yaml::Array(rs)) => rs
                    .iter()
                    .filter_map(|ri| {
                        let re = match ri {
                            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
                            _ => return None,
                        };
                        let rget = |name: &str| -> Option<&Yaml> {
                            re.iter().find_map(|(k, v)| match k {
                                Yaml::Str(s) | Yaml::Symbol(s) if s == name => Some(v),
                                _ => None,
                            })
                        };
                        let raw_pts = rget("points");
                        Some(ParsedRating {
                            id: rget("id").map(as_str).unwrap_or_default(),
                            description: rget("description").map(as_str).unwrap_or_default(),
                            long_description: rget("long_description")
                                .map(as_str)
                                .unwrap_or_default(),
                            points: raw_pts.and_then(as_f64).unwrap_or(0.0),
                            points_is_int: matches!(raw_pts, Some(Yaml::Int(_))),
                        })
                    })
                    .collect(),
                _ => vec![],
            };
            Some(ParsedCriterion {
                id,
                description,
                long_description,
                points,
                points_is_int,
                mastery_points,
                learning_outcome_id,
                ignore_for_scoring,
                criterion_use_range,
                ratings,
            })
        })
        .collect()
}

fn parse_saved_comments(summary_data_raw: Option<&str>) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    let Some(s) = summary_data_raw.filter(|s| !s.trim().is_empty()) else {
        return out;
    };
    let Ok(val) = yaml::decode(s) else {
        return out;
    };
    let entries = match val {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return out,
    };
    let Some(saved) = entries.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == "saved_comments" => Some(v),
        _ => None,
    }) else {
        return out;
    };
    let sc_entries = match saved {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return out,
    };
    for (k, v) in sc_entries {
        let key = match k {
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            _ => continue,
        };
        if let Yaml::Array(arr) = v {
            let list: Vec<String> = arr
                .iter()
                .filter_map(|x| match x {
                    Yaml::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            out.insert(key, list);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_rubric_full(
    course: &db::SgCourse,
    assoc: &db::SgRubricAssociation,
    rubric: &db::SgRubric,
    base_url: &str,
    find_png: &str,
    rubric_comment_png: &str,
    assessing: bool,
    can_manage_rubrics: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    show_grading_checkbox: bool,
    assessments_count: i64,
) -> Result<String, Fallback> {
    render_rubric_full_inner(
        course.id,
        assoc,
        rubric,
        base_url,
        find_png,
        rubric_comment_png,
        assessing,
        can_manage_rubrics,
        non_scoring_rubrics,
        range_rating_enabled,
        show_grading_checkbox,
        assessments_count,
        false,
        assoc.hide_points.unwrap_or(false),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_rubric_full_for_show(
    course_id: i64,
    assoc: &db::SgRubricAssociation,
    rubric: &db::SgRubric,
    base_url: &str,
    find_png: &str,
    rubric_comment_png: &str,
    assessing: bool,
    can_manage_rubrics: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    show_grading_checkbox: bool,
    assessments_count: i64,
    anonymize_student: bool,
    hide_points: bool,
) -> Result<String, Fallback> {
    render_rubric_full_inner(
        course_id,
        assoc,
        rubric,
        base_url,
        find_png,
        rubric_comment_png,
        assessing,
        can_manage_rubrics,
        non_scoring_rubrics,
        range_rating_enabled,
        show_grading_checkbox,
        assessments_count,
        anonymize_student,
        hide_points,
    )
}

pub(crate) fn render_rubric_dialog() -> Result<String, Fallback> {
    templates()
        .get_template("rubric_dialog.html")
        .and_then(|t| t.render(context! {}))
        .map_err(|e| Fallback::template_error("rubric_dialog", &e))
}

#[allow(clippy::too_many_arguments)]
fn render_rubric_full_inner(
    course_id: i64,
    assoc: &db::SgRubricAssociation,
    rubric: &db::SgRubric,
    base_url: &str,
    find_png: &str,
    rubric_comment_png: &str,
    assessing: bool,
    can_manage_rubrics: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    show_grading_checkbox: bool,
    assessments_count: i64,
    anonymize_student: bool,
    hide_points: bool,
) -> Result<String, Fallback> {
    let saved_comments_map = parse_saved_comments(assoc.summary_data.as_deref());
    let raw_criteria = parse_rubric_criteria_for_view(rubric.data.as_deref());
    let criteria_tpl: Vec<Tpl> = raw_criteria
        .iter()
        .map(|c| {
            let ratings_src: Vec<ParsedRating> = if c.ratings.is_empty() {
                vec![
                    ParsedRating {
                        id: "blank".into(),
                        description: "Full Marks".into(),
                        long_description: String::new(),
                        points: 5.0,
                        points_is_int: true,
                    },
                    ParsedRating {
                        id: "blank_2".into(),
                        description: "No Marks".into(),
                        long_description: String::new(),
                        points: 0.0,
                        points_is_int: true,
                    },
                ]
            } else {
                c.ratings.clone()
            };
            let len = ratings_src.len();
            let ratings_tpl: Vec<Tpl> = ratings_src
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    let last = idx == len - 1;
                    let edge = idx == 0 || last;
                    let next_r = ratings_src.get(idx + 1);
                    let min_pts = next_r.map(|nr| nr.points).unwrap_or(0.0);
                    let min_pts_str = match next_r {
                        Some(nr) if nr.points_is_int => format!("{}", nr.points.round() as i64),
                        Some(nr) => format_float_one_dec(nr.points),
                        None => "0".to_string(),
                    };
                    let infinitesimal = (min_pts - r.points).abs() < 1e-9;
                    let use_range =
                        c.criterion_use_range && !infinitesimal && range_rating_enabled;
                    context! {
                        id => r.id.as_str(),
                        description => r.description.as_str(),
                        long_description => r.long_description.as_str(),
                        points_rounded => format_round_if_whole(r.points),
                        min_points => min_pts_str,
                        edge,
                        last,
                        infinitesimal,
                        use_range,
                    }
                })
                .collect();

            let sc_list: Vec<Tpl> = saved_comments_map
                .get(&c.id)
                .map(|v| {
                    v.iter()
                        .map(|s| {
                            let short: String = s.chars().take(51).collect();
                            context! { full => s.as_str(), short }
                        })
                        .collect()
                })
                .unwrap_or_default();

            context! {
                id => c.id.as_str(),
                description => c.description.as_str(),
                long_description => c.long_description.as_str(),
                learning_outcome_id => c.learning_outcome_id.is_some(),
                learning_outcome_id_str => c.learning_outcome_id.map(|n| n.to_string()).unwrap_or_default(),
                ignore_for_scoring => c.ignore_for_scoring,
                mastery_points_str => c.mastery_points.map(format_round_if_whole).unwrap_or_default(),
                range_visible => range_rating_enabled && c.learning_outcome_id.is_none(),
                use_range_checked => c.criterion_use_range && range_rating_enabled,
                points_str => if c.points_is_int {
                    format!("{}", c.points.round() as i64)
                } else {
                    format_float_one_dec(c.points)
                },
                points_rounded => format_round_if_whole(c.points),
                has_saved_comments => !sc_list.is_empty(),
                saved_comments => sc_list,
                ratings => ratings_tpl,
            }
        })
        .collect();

    let assoc_hide_points = assoc.hide_points.unwrap_or(false);
    templates()
        .get_template("rubric_full.html")
        .and_then(|t| {
            t.render(context! {
                course_id,
                association_id => assoc.id,
                rubric_id => rubric.id,
                rubric_title => rubric.title.as_deref().unwrap_or("Some Rubric"),
                base_url,
                find_png,
                rubric_comment_png,
                assessing,
                use_for_grading => assoc.use_for_grading.unwrap_or(false),
                free_form => rubric.free_form_criterion_comments.unwrap_or(false),
                rubric_hide_score_total => rubric.hide_score_total.unwrap_or(false),
                assoc_hide_score_total => assoc.hide_score_total.unwrap_or(false),
                hide_outcome_results => assoc.hide_outcome_results.unwrap_or(false),
                hide_points,
                assoc_hide_points,
                anonymize_student,
                can_update_association => can_manage_rubrics,
                can_delete_association => can_manage_rubrics,
                can_update_rubric => can_manage_rubrics && !rubric.read_only.unwrap_or(false),
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox,
                assessments_count,
                points_possible_rounded => format_round_if_whole(rubric.points_possible.unwrap_or(5.0)),
                criteria => criteria_tpl,
            })
        })
        .map_err(|e| Fallback::template_error("rubric_full", &e))
}

fn render_rubric_summary(rubric: &db::SgRubric, checkpointed: bool) -> Result<String, Fallback> {
    let raw_criteria = parse_rubric_criteria_for_view(rubric.data.as_deref());
    let criteria_tpl: Vec<Tpl> = raw_criteria
        .iter()
        .map(|c| {
            let ratings_src: Vec<ParsedRating> = if c.ratings.is_empty() {
                vec![
                    ParsedRating {
                        id: "blank".into(),
                        description: "Full Marks".into(),
                        long_description: String::new(),
                        points: 5.0,
                        points_is_int: true,
                    },
                    ParsedRating {
                        id: "blank_2".into(),
                        description: "No Marks".into(),
                        long_description: String::new(),
                        points: 0.0,
                        points_is_int: true,
                    },
                ]
            } else {
                c.ratings.clone()
            };
            let len = ratings_src.len();
            let ratings_tpl: Vec<Tpl> = ratings_src
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    context! {
                        id => r.id.as_str(),
                        description => r.description.as_str(),
                        edge => idx == 0 || idx == len - 1,
                    }
                })
                .collect();
            context! {
                id => c.id.as_str(),
                truncated_description => truncate_text(&c.description, 50),
                long_description => c.long_description.as_str(),
                learning_outcome_id => c.learning_outcome_id.is_some(),
                learning_outcome_id_str => c.learning_outcome_id.map(|n| n.to_string()).unwrap_or_default(),
                ignore_for_scoring => c.ignore_for_scoring,
                points_str => if c.points_is_int {
                    format!("{}", c.points.round() as i64)
                } else {
                    format_float_one_dec(c.points)
                },
                ratings => ratings_tpl,
            }
        })
        .collect();

    templates()
        .get_template("rubric_summary.html")
        .and_then(|t| {
            t.render(context! {
                rubric_id => rubric.id,
                rubric_title => rubric.title.as_deref().unwrap_or("Title"),
                free_form => rubric.free_form_criterion_comments.unwrap_or(false),
                points_possible_str => format_float_one_dec(rubric.points_possible.unwrap_or(5.0)),
                checkpointed,
                criteria => criteria_tpl,
            })
        })
        .map_err(|e| Fallback::template_error("rubric_summary", &e))
}

fn extract_rubric_outcome_ids(raw_yaml: Option<&str>) -> Vec<i64> {
    let Some(s) = raw_yaml.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(val) = yaml::decode(s) else {
        return vec![];
    };
    let json_val = yaml_to_json(&val);
    let Some(arr) = json_val.as_array() else {
        return vec![];
    };
    let mut ids = Vec::new();
    for crit in arr {
        let Some(v) = crit.get("learning_outcome_id") else {
            continue;
        };
        let id = v
            .as_i64()
            .or_else(|| v.as_str().and_then(|t| t.trim().parse::<i64>().ok()));
        if let Some(id) = id {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}
