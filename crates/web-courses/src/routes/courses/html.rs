//! HTML pages owned by the `courses` route group:
//! - `GET /courses/{course_id}/users` (`context#roster`, 180 check-suite reqs)
//! - `GET /courses/{course_id}/link_validator` (`courses#link_validator`, 3 reqs)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_db::enrollments_store as estore;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as pedb;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::Policy;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    account_inherited_bool, insert_student_context_cards_js_env, insert_tutorial_js_env,
};
use crate::page::nav::{Crumb, TAB_PEOPLE};
use crate::page::rce::ToolContext;
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const LINK_VALIDATOR_RIGHTS: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

const ROSTER_RIGHTS: &[&str] = &[
    "read_roster",
    "send_messages",
    "manage",
    "manage_students",
    "read_sis",
    "manage_sis",
    "view_user_logins",
    "read_reports",
    "manage_groups_add",
    "participate_as_student",
    "allow_course_admin_actions",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "generate_observer_pairing_code",
    "read_prior_roster",
    "view_all_grades",
    "read_as_admin",
    "add_teacher_to_course",
    "remove_teacher_from_course",
    "add_ta_to_course",
    "remove_ta_from_course",
    "add_designer_to_course",
    "remove_designer_from_course",
    "add_student_to_course",
    "remove_student_from_course",
    "add_observer_to_course",
    "remove_observer_from_course",
    "use_student_view",
];

const BUILTIN_ROLES: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
    (
        "StudentEnrollment",
        "roles.student",
        "Student",
        "roles.students",
        "Students",
        "add_student_to_course",
        "remove_student_from_course",
    ),
    (
        "TeacherEnrollment",
        "roles.teacher",
        "Teacher",
        "roles.teachers",
        "Teachers",
        "add_teacher_to_course",
        "remove_teacher_from_course",
    ),
    (
        "TaEnrollment",
        "roles.ta",
        "TA",
        "roles.tas",
        "TAs",
        "add_ta_to_course",
        "remove_ta_from_course",
    ),
    (
        "DesignerEnrollment",
        "roles.designer",
        "Designer",
        "roles.designers",
        "Designers",
        "add_designer_to_course",
        "remove_designer_from_course",
    ),
    (
        "ObserverEnrollment",
        "roles.observer",
        "Observer",
        "roles.observers",
        "Observers",
        "add_observer_to_course",
        "remove_observer_from_course",
    ),
];

pub async fn link_validator(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| link_validator_page(req, course_id, headers)).await
}

pub async fn course_roster(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_roster_page(req, course_id, headers)).await
}

async fn root_flag_enabled(req: &Req, shell: &Shell, name: &str) -> Result<bool, Fallback> {
    account_flag_enabled(req, shell, shell.root.id, name).await
}

async fn account_flag_enabled(req: &Req, shell: &Shell, account_id: i64, name: &str) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = FlagTarget::load(&fenv, ContextRef::Account(account_id))
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

async fn link_validator_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    // the page shows no times and reads only the domain root
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load_any_root(&req, &shell, cid, LINK_VALIDATOR_RIGHTS).await?;
    let allowed = LINK_VALIDATOR_RIGHTS.iter().any(|r| ctx.can(r));
    if !allowed {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    }

    let pool = req.ctx.app.db.default_pool();
    let poll_timeout: f64 = canvas_db::settings::get(pool, "link_validator_poll_timeout")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(10000.0);
    let poll_timeout_initial: f64 =
        canvas_db::settings::get(pool, "link_validator_poll_timeout_initial")
            .await?
            .and_then(|s| s.parse().ok())
            .unwrap_or(2000.0);
    let confetti = root_flag_enabled(&req, &shell, "confetti_for_valid_links").await?;

    let course_name = ctx.course.name.clone().unwrap_or_default();
    let mut env = Map::new();
    env.insert(
        "validation_api_url".into(),
        json!(format!("{}/api/v1/courses/{cid}/link_validation", req.base_url())),
    );
    env.insert("validation_poll_timeout".into(), json!(poll_timeout));
    env.insert("validation_poll_timeout_initial".into(), json!(poll_timeout_initial));
    env.insert("VALIDATION_CONFETTI_ENABLED".into(), json!(confetti));

    let l = shell.locale.as_str();
    let heading = crate::i18n::t(l, "courses.link_validator.link_validator", "Course Link Validator", &[]);
    let desc = crate::i18n::t_inferred(
        l,
        "The course link validator searches course content for invalid or unreachable links and images.",
        &[],
    );
    let page_title_prefix = crate::i18n::t(l, "courses.link_validator.page_title", "Course Link Validator", &[]);
    let content = format!(
        "<div id=\"link_validator\">\n  <h1>\n    {}\n  </h1>\n  <div>\n    {}\n  </div>\n  <div id=\"link_validator_wrapper\"></div>\n</div>",
        crate::redirect::html_escape(&heading),
        crate::redirect::html_escape(&desc),
    );

    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&page_title_prefix, &course_name])),
        // the action calls no `js_env`; the view's first call copies a nil `@js_env`
        js_env_from_view: true,
        js_bundles: vec!["course_link_validator"],
        css_bundles: vec!["course_link_validator"],
        env,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn course_roster_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    if req.ctx.login.is_none() {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::halted_before_cache_buster);
    }
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `get_context` finds a course under any root; below, `@context.root_account`
    // is the course's root, `@domain_root_account` the shell's
    let ctx = CourseShell::load_any_root(&req, &shell, cid, ROSTER_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let course = cdb::course_by_id(pool, cid).await?.ok_or_else(|| Fallback::after_write("course row"))?;
    if !ctx.can("read_roster") {
        // `render_unauthorized_action`, before `page_has_instui_topnav`
        let public = course.is_public.unwrap_or(false).then(|| course.name.clone().unwrap_or_default());
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req, &shell, &headers, Box::new(move |p| ctx.page(Page { js_env_from_view: true, ..p })), public.as_deref(), None, false,
        )
        .await;
    }
    // The access after_action is skipped if role resolution raises.
    let roles = cdb::course_roles_for_account(pool, course.root_account_id).await?;
    let builtin_role_ids: HashMap<&str, i64> = roles
        .iter()
        .filter(|r| r.workflow_state == "built_in")
        .map(|r| (r.base_role_type.as_str(), r.id))
        .collect();
    if ctx.tab_enabled(TAB_PEOPLE) && BUILTIN_ROLES
        .iter()
        .any(|(name, _, _, _, _, _, _)| !builtin_role_ids.contains_key(*name))
    {
        // Role.all_enrollment_roles_for_account calls .id on the missing role.
        use crate::page::error_pages::ErrorAt;
        crate::after_write::note_error_at(ErrorAt { student_view: true, ..ErrorAt::new("Course", cid, None) });
        return Err(Fallback::nil_method("id"));
    }

    // `log_asset_access(["roster", @context], "roster", "other")`
    let membership_type = cdb::first_course_enrollment_type(pool, cid, me).await?;
    let _ = cdb::log_course_asset_access(
        pool,
        me,
        cid,
        course.root_account_id,
        &format!("roster:course_{cid}"),
        "roster",
        "other",
        membership_type.as_deref(),
        course.name.as_deref().or(Some("")),
        req.ctx.clock.now_naive(),
    )
    .await;
    if !ctx.tab_enabled(TAB_PEOPLE) {
        // `render_tab_disabled`: the after_actions still log the access above
        let msg = crate::i18n::t(&shell.locale, "application.notices.page_disabled_for_course", "That page has been disabled for this course", &[]);
        let res = crate::routes::modules::redirect_302(&format!("{}/courses/{cid}", req.base_url()), true)?;
        return Ok(crate::routes::auth::session_cookie::with_flash(&req.ctx, res, "notice", &msg));
    }
    let modernized_people = account_flag_enabled(&req, &shell, course.root_account_id, "people_page_modernization").await?;
    let course_root_settings = if course.root_account_id == shell.root.id {
        shell.root_settings.clone()
    } else {
        let root = canvas_db::accounts::layout(pool, course.root_account_id).await?.ok_or(Fallback::NOT_FOUND)?;
        Settings::parse(root.settings.as_deref())
    };

    let now = req.ctx.clock.now_naive();
    let completed = course.workflow_state == "completed";
    let term_end_at = estore::term_by_id(pool, course.root_account_id, course.enrollment_term_id)
        .await?
        .and_then(|t| t.end_at);
    let soft_concluded = if course.restrict_enrollments_to_course_dates.unwrap_or(false)
        && course.conclude_at.is_some()
    {
        course.conclude_at.unwrap() < now.into()
    } else {
        term_end_at.is_some_and(|e| e < now.into())
    };
    let concluded = completed || soft_concluded;
    let is_master_course = !cdb::master_course_ids(pool, &[cid]).await?.is_empty();

    // Check if viewer can see full roster for accurate role counts and CONTEXTS
    let read_as_admin = ctx.can("read_as_admin");
    // `enrollment_visibility_level_for(@current_user)`: what `users_visible_to` counts
    let vis_rows = cdb::course_section_visibilities(pool, cid, me).await?;
    let limited_to_section = !vis_rows.is_empty() && vis_rows.iter().all(|v| v.1);
    let has_admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
        .iter()
        .any(|r| ctx.can(r));
    let sections_of = || vis_rows.iter().map(|v| v.0).collect::<Vec<_>>();
    let visibility = if !(ctx.can("read_roster") || has_admin) {
        cdb::Visibility::Restricted(vis_rows.iter().filter_map(|v| v.2).chain([me]).collect())
    } else if limited_to_section {
        if has_admin { cdb::Visibility::Sections(sections_of()) } else { cdb::Visibility::SectionsLimited(sections_of()) }
    } else if has_admin {
        cdb::Visibility::Full
    } else {
        cdb::Visibility::Limited
    };

    let chain_rows = pedb::account_chain_settings(pool, course.account_id).await?;
    let chain_ids: Vec<i64> = chain_rows.iter().map(|a| a.id).collect();
    let allow_assign_to_diff_tags =
        account_inherited_bool(&chain_rows, "allow_assign_to_differentiation_tags", false);

    let role_counts: HashMap<String, i64> =
        cdb::course_builtin_role_counts(pool, cid, course.root_account_id, &visibility)
            .await?
            .into_iter()
            .collect();
    let custom_roles = cdb::account_chain_custom_course_roles(pool, &chain_ids).await?;
    let custom_role_counts: HashMap<i64, i64> = if custom_roles.is_empty() {
        HashMap::new()
    } else {
        cdb::course_custom_role_counts(pool, cid, course.root_account_id, &visibility)
            .await?
            .into_iter()
            .collect()
    };

    let l = shell.locale.as_str();
    let mut all_roles: Vec<Value> = Vec::with_capacity(BUILTIN_ROLES.len() + custom_roles.len());
    for &(base, label_key, label_def, plural_key, plural_def, add_right, del_right) in BUILTIN_ROLES {
        let bp_blocked = is_master_course
            && matches!(base, "StudentEnrollment" | "ObserverEnrollment");
        let addable = ctx.can(add_right) && !bp_blocked;
        let deleteable = ctx.can(del_right);
        all_roles.push(json!({
            "base_role_name": base,
            "name": base,
            "label": crate::i18n::t(l, label_key, label_def, &[]),
            "plural_label": crate::i18n::t(l, plural_key, plural_def, &[]),
            "id": builtin_role_ids[base],
            "count": role_counts.get(base).copied().unwrap_or(0),
            "addable_by_user": addable,
            "deleteable_by_user": deleteable,
        }));
        for cr in custom_roles.iter().filter(|cr| cr.base_role_type == base) {
            all_roles.push(json!({
                "id": cr.id,
                "base_role_name": cr.base_role_type,
                "name": cr.name,
                "label": cr.name,
                "asset_string": format!("role_{}", cr.id),
                "workflow_state": cr.workflow_state,
                "count": custom_role_counts.get(&cr.id).copied().unwrap_or(0),
                "addable_by_user": addable,
                "deleteable_by_user": deleteable,
            }));
        }
    }

    let sections = cdb::course_active_sections(pool, cid).await?;
    let default_section_id = cdb::course_default_section_id(pool, cid).await?;
    let sections_env: Vec<Value> = sections
        .iter()
        .map(|s| json!({ "id": s.id.to_string(), "name": s.name }))
        .collect();

    let can_manage_tags = ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"]
        .iter()
        .any(|r| ctx.can(r));
    let roster_groups = cdb::course_active_groups_for_roster(pool, cid).await?;

    let course_name = course.name.clone().unwrap_or_default();
    let base_url = req.base_url();
    let available = course.workflow_state == "available";
    // `load_all_contexts(context: @context)` adds the course as `:current`
    let course_ctx_state = "active";
    let course_ctx_available = available;
    // `term_for_course`: nil for the default term
    let term = pedb::enrollment_term_name(pool, course.enrollment_term_id)
        .await?
        .filter(|n| n != "Default Term");
    let mut contexts_courses = Map::new();
    contexts_courses.insert(
        cid.to_string(),
        json!({
            "id": cid,
            "url": format!("{base_url}/courses/{cid}"),
            "name": course_name,
            "type": "course",
            "term": term,
            "state": course_ctx_state,
            "available": course_ctx_available,
            "default_section_id": default_section_id,
            "allow_differentiation_tags": allow_assign_to_diff_tags,
            "permissions": {},
        }),
    );
    let mut contexts_groups = Map::new();
    let mut contexts_tags = Map::new();
    for g in &roster_groups {
        let state = if g.workflow_state == "available" { "active" } else { "inactive" };
        if g.non_collaborative {
            if allow_assign_to_diff_tags && can_manage_tags {
                contexts_tags.insert(
                    g.id.to_string(),
                    json!({
                        "id": g.id,
                        "name": g.name,
                        "type": "differentiation_tag",
                        "state": state,
                        "parent": { "course": cid },
                        "context_name": course_name,
                        "category": g.category_name,
                        "permissions": {},
                    }),
                );
            }
        } else {
            contexts_groups.insert(
                g.id.to_string(),
                json!({
                    "id": g.id,
                    "name": g.name,
                    "type": "group",
                    "state": state,
                    "parent": { "course": cid },
                    "context_name": course_name,
                    "category": g.category_name,
                    "permissions": {},
                }),
            );
        }
    }
    // `enrollment_visibility_level_for(require_message_permission: true)`:
    // `:restricted` without `send_messages`, else `:sections` or `:full`
    let mut contexts_sections = Map::new();
    let ctx_sections = sections.iter().filter(|s| {
        ctx.can("send_messages") && (!limited_to_section || vis_rows.iter().any(|v| v.0 == s.id))
    });
    for s in ctx_sections {
        contexts_sections.insert(
            s.id.to_string(),
            json!({
                "id": s.id,
                "name": s.name,
                "type": "section",
                "term": term,
                "state": "active",
                "parent": { "course": cid },
                "context_name": course_name,
            }),
        );
    }
    let contexts_val = json!({
        "courses": contexts_courses,
        "groups": contexts_groups,
        "sections": contexts_sections,
        "differentiation_tags": contexts_tags,
    });

    let active_granular: Vec<&str> = [
        ("add_teacher_to_course", "TeacherEnrollment"),
        ("add_ta_to_course", "TaEnrollment"),
        ("add_designer_to_course", "DesignerEnrollment"),
        ("add_student_to_course", "StudentEnrollment"),
        ("add_observer_to_course", "ObserverEnrollment"),
    ]
    .iter()
    .filter(|(r, _)| ctx.can(r))
    .map(|(_, role)| *role)
    .collect();
    let can_add_enrollments = !active_granular.is_empty();
    let can_add_groups = ctx.can("manage_groups_add")
        || (ctx.can("participate_as_student")
            && course.allow_student_organized_groups.unwrap_or(true));
    let user_is_instructor = cdb::course_user_is_instructor(pool, cid, me).await?;
    let self_registration = course_root_settings.get("self_registration").is_some_and(|v| {
        matches!(
            v.as_str(),
            Some("all" | "observer")
        )
    });

    let course_settings = Settings::parse(course.settings.as_deref());
    let hide_sections_flag = course_settings.truthy("hide_sections_on_course_users_page");
    let user_active_types = cdb::course_user_active_enrollment_types(pool, cid, me).await?;
    let hide_sections_on_roster = sections.len() > 1
        && hide_sections_flag
        && !user_active_types.is_empty()
        && user_active_types
            .iter()
            .all(|t| t == "StudentEnrollment" || t == "StudentViewEnrollment");

    let pending_invitations = cdb::course_invited_distinct_user_count(pool, cid, &visibility).await?;
    let student_count = if allow_assign_to_diff_tags {
        Some(cdb::course_student_enrollment_count(pool, cid).await?)
    } else {
        None
    };

    let concluded_sections: Vec<String> = if concluded {
        let mut secs = estore::active_sections_for_course(pool, cid).await?;
        secs.sort_by_key(|s| s.id);
        secs.into_iter()
            .filter(|s| {
                if s.restrict_enrollments_to_section_dates.unwrap_or(false) && s.end_at.is_some() {
                    s.end_at.unwrap() < now.into()
                } else {
                    true
                }
            })
            .map(|s| format!("section_{}", s.id))
            .collect()
    } else {
        vec![]
    };

    let js_permissions = json!({
        "read_sis": ctx.can("read_sis") || ctx.can("manage_sis"),
        "view_user_logins": ctx.can("view_user_logins"),
        "manage_students": ctx.can("manage_students") && !is_master_course,
        "add_users_to_course": can_add_enrollments,
        "active_granular_enrollment_permissions": active_granular,
        "read_reports": ctx.can("read_reports"),
        "can_add_groups": can_add_groups,
        "can_allow_course_admin_actions": ctx.can("allow_course_admin_actions"),
        "can_manage_differentiation_tags": can_manage_tags,
        "can_generate_observer_pairing_code": ctx.can("generate_observer_pairing_code"),
        "can_read_prior_roster": ctx.can("read_prior_roster"),
        "can_read_roster": ctx.can("read_roster"),
        "can_view_all_grades": ctx.can("view_all_grades"),
        "self_registration": self_registration,
        "user_is_instructor": user_is_instructor,
        "allow_assign_to_differentiation_tags": allow_assign_to_diff_tags,
    });

    let mut env = Map::new();
    env.insert("ALL_ROLES".into(), Value::Array(all_roles));
    env.insert("SECTIONS".into(), Value::Array(sections_env));
    env.insert("CONCLUDED_SECTIONS".into(), json!(concluded_sections));
    env.insert("SEARCH_URL".into(), json!(format!("{base_url}/search/recipients")));
    env.insert("COURSE_ROOT_URL".into(), json!(format!("/courses/{cid}")));
    env.insert("CONTEXTS".into(), contexts_val);
    env.insert(
        "resend_invitations_url".into(),
        json!(format!("{base_url}/courses/{cid}/re_send_invitations")),
    );
    env.insert("permissions".into(), js_permissions);
    env.insert(
        "course".into(),
        json!({
            "id": cid,
            "completed": completed,
            "soft_concluded": soft_concluded,
            "concluded": concluded,
            "available": available,
            "pendingInvitationsCount": pending_invitations,
            "hideSectionsOnCourseUsersPage": hide_sections_on_roster,
            "groups_url": format!("/courses/{cid}/groups"),
            "prior_enrollments_url": format!("/courses/{cid}/users/prior"),
            "interactions_report_url": format!("{base_url}/users/{me}/teacher_activity/course/{cid}"),
            "user_services_url": format!("/courses/{cid}/user_services"),
            "observer_pairing_codes_url": format!("{base_url}/courses/{cid}/observer_pairing_codes.csv"),
            "course_student_count": student_count,
            "max_differentiation_tag_per_course": if allow_assign_to_diff_tags { json!(40) } else { Value::Null },
            "max_variants_per_tag_category": if allow_assign_to_diff_tags { json!(10) } else { Value::Null },
        }),
    );

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;

    if can_add_enrollments {
        env.insert("ROOT_ACCOUNT_NAME".into(), json!(shell.root.name));
        let open_reg = course_root_settings.truthy("open_registration");
        let can_manage_logins = if open_reg {
            true
        } else {
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(course.root_account_id), AccountId(shell.site_admin)],
                ..Default::default()
            };
            let facts = load_groups(pool, &scope).await?;
            let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
            let now = req.ctx.clock.now_naive();
            pflags
                .settle(&fenv, |features| {
                    let pol = Policy::new(&facts, features, now);
                    pol.grants(
                        &facts.accounts[&AccountId(course.root_account_id)],
                        Some(UserId(me)),
                        "manage_user_logins",
                    )
                })
                .await?
        };
        if open_reg || can_manage_logins {
            env.insert(
                "INVITE_USERS_URL".into(),
                json!(format!("{base_url}/courses/{cid}/invite_users")),
            );
        }
    }

    if read_as_admin {
        insert_student_context_cards_js_env(
            &mut env,
            pool,
            &base_url,
            ToolContext::Course(cid),
            &chain_ids,
            |r| ctx.try_can(r),
            ctx.analytics_2,
        )
        .await?;
    }


    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(TAB_PEOPLE))
        .then(|| format!("/courses/{cid}/student_view/1"));

    let people_t = crate::i18n::t_inferred(l, "People", &[]);
    if modernized_people {
        // `context_controller.rb:169`: `add_crumb t("People"), ...; js_bundle :course_people_new; render html: "", layout: true`
        let page = ctx.page(Page {
            js_bundles: vec!["course_people_new"],
            env,
            crumbs: vec![Crumb::link(people_t, format!("/courses/{cid}/users"))],
            active_tab: Some("people".into()),
            content: String::new(),
            instui_topnav: true,
            student_view_button,
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
    }

    // `roster.html.erb:40`
    env.insert("canManageCourse".into(), json!(ctx.can("manage")));

    // Render `app/views/context/roster.html.erb` + `_roster_right_side.html.erb`
    let mut menu = String::new();
    // `can_do` with several rights is `grants_any_right?`
    if ctx.can("allow_course_admin_actions")
        || ctx.can("manage_students")
        || ctx.can("read_prior_roster")
    {
        let txt = crate::i18n::t_inferred(l, "View Prior Enrollments", &[]);
        menu.push_str(&format!(
            "        <li role=\"presentation\">\n        <a href=\"/courses/{cid}/users/prior\"><i class=\"icon-clock\"></i>{}</a>\n        </li>\n",
            crate::redirect::html_escape(&txt),
        ));
    }
    if user_is_instructor && ctx.can("read_reports") && ctx.can("view_all_grades") {
        let txt = crate::i18n::t_inferred(l, "Student Interactions Report", &[]);
        menu.push_str(&format!(
            "        <li role=\"presentation\">\n        <a href=\"{base_url}/users/{me}/teacher_activity/course/{cid}\"><i class=\"icon-user\"></i>{}</a>\n        </li>\n",
            crate::redirect::html_escape(&txt),
        ));
    }
    if ctx.can("read_roster") {
        let txt = crate::i18n::t(l, "context.roster_right_side.links.view_services", "View Registered Services", &[]);
        menu.push_str(&format!(
            "      <li role=\"presentation\">\n      <a href=\"/courses/{cid}/user_services\"><i class=\"icon-link\"></i>{}</a>\n      </li>\n",
            crate::redirect::html_escape(&txt),
        ));
    }
    if self_registration && ctx.can("generate_observer_pairing_code") {
        let txt = crate::i18n::t_inferred(l, "Export Pairing Codes", &[]);
        menu.push_str(&format!(
            "      <li role=\"presentation\">\n      <a href=\"{base_url}/courses/{cid}/observer_pairing_codes.csv\"><i class=\"icon-export\"></i>{}</a>\n      </li>\n",
            crate::redirect::html_escape(&txt),
        ));
    }

    let content = format!(
        concat!(
            "<div class=\"ic-Action-header\">\n",
            "  <div class=\"ic-Action-header__Primary\">\n",
            "    <h1 class=\"screenreader-only\">{people}</h1>\n",
            "  </div>\n",
            "  <div class=\"ic-Action-header__Secondary\">\n",
            "    <div id=\"people-options\" class=\"al-dropdown__container\" style=\"position: relative;\">\n",
            "  <button type=\"button\" class=\"al-trigger Button\">\n",
            "    <i class=\"icon-more\" aria-hidden=\"true\"></i>\n",
            "    <span class=\"screenreader-only\">More Options</span>\n",
            "  </button>\n",
            "  <ul class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\">\n",
            "{menu}",
            "  </ul>\n",
            "</div>\n",
            "  </div>\n",
            "</div>"
        ),
        people = crate::redirect::html_escape(&people_t),
        menu = menu,
    );

    let roster_title = crate::i18n::t_inferred(l, "Course Roster", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&roster_title, &course_name])),
        js_bundles: vec!["roster"],
        css_bundles: vec!["roster", "addpeople"],
        env,
        crumbs: vec![Crumb::link(people_t, format!("/courses/{cid}/users"))],
        active_tab: Some("people".into()),
        content,
        instui_topnav: true,
        student_view_button,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
